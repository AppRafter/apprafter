// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// WI-664 holds the D.5 contracts to the generated wire facts they sit on: the four frozen event
// names, and the active command surface (72 registered, 13 allowed while locked since
// WI-1123's Unpin prepare joined WI-1116's Rollback prepare, which
// joined WI-1110's Restart prepare, which
// joined WI-1099's Remove prepare, which
// joined WI-1089's local Generate surface, which
// joined WI-1085's registration prepare,
// WI-1081's Add-source inspection and WI-1070's D.6 app-open operation,
// WI-1065's app-logs operation and WI-1057's app status and WI-1053's app list)
// that holds the ten D.5 commands since WI-813. Everything else here is
// compile-only: exported `Expect<Equal>> witnesses and never-invoked probes that only the
// project's own `tsc --noEmit` (in `bun run lint`) checks — Bun's transpile-only test run proves
// none of it, and no probe is ever invoked.
import { expect, test } from 'bun:test';
import type { D5Api, D5EventPayloads } from './d5-contracts';
import { ALLOWED_WHILE_LOCKED, COMMANDS } from './generated/commands';
import { INBOX_CHANGED, NAVIGATE, PULSE_CHANGED, WINDOW_VISIBILITY } from './generated/events';
import type { InboxId } from './generated/InboxId';
import type { InboxItem } from './generated/InboxItem';
import type { LiveRead } from './generated/LiveRead';
import type { Navigate } from './generated/Navigate';
import type { NotifierInfo } from './generated/NotifierInfo';
import type { OpId } from './generated/OpId';
import type { PlatformReport } from './generated/PlatformReport';
import type { ReadId } from './generated/ReadId';
import type { StatusReport } from './generated/StatusReport';
import type { TopRead } from './generated/TopRead';
import type { TopReport } from './generated/TopReport';
import type { WindowVisibility } from './generated/WindowVisibility';

/** The ten D.5 commands' wire names: frozen in the generated catalog since WI-813. */
const D5_COMMANDS = [
  'cluster_status',
  'cluster_top',
  'platform_show',
  'read_cancel',
  'op_start_node_status',
  'notifier_info',
  'notifier_set_target',
  'inbox_list',
  'inbox_mark',
  'inbox_mark_all_read',
] as const;

test('the four frozen D5 event names are exactly the generated frozen ones', () => {
  const frozen = [PULSE_CHANGED, INBOX_CHANGED, WINDOW_VISIBILITY, NAVIGATE];
  expect(frozen).toHaveLength(4);
  expect(new Set(frozen).size).toBe(4);
  expect([...frozen].sort()).toEqual([
    'inbox-changed',
    'navigate',
    'pulse-changed',
    'window-visibility',
  ]);
});

// Add's target hints, like the other target reads, require an unlocked store.
test('the generated surface is 145 commands with 13 locked, and holds all D.5–D.12 commands — none answered while locked', () => {
  expect(COMMANDS).toHaveLength(145);
  expect(ALLOWED_WHILE_LOCKED).toHaveLength(13);
  for (const command of D5_COMMANDS) {
    expect(COMMANDS, command).toContain(command);
    expect(ALLOWED_WHILE_LOCKED, command).not.toContain(command);
  }
  // The D.6 additions: the read-only app list (WI-1053), one exact
  // registration's status (WI-1057), the Add wizard's one local source
  // inspection (WI-1081, the chosen folder and its optional remote), the
  // registration's streamed-logs operation (WI-1065, the operation lifecycle)
  // and the registration's managed port-forward with its typed ready fact
  // (WI-1070, the same lifecycle) — registered beside the D.5 reads, never
  // answered while locked.
  expect(COMMANDS).toContain('app_add_hints');
  expect(ALLOWED_WHILE_LOCKED).not.toContain('app_add_hints');
  expect(COMMANDS, 'app_list').toContain('app_list');
  expect(ALLOWED_WHILE_LOCKED, 'app_list').not.toContain('app_list');
  expect(COMMANDS, 'app_status').toContain('app_status');
  expect(ALLOWED_WHILE_LOCKED, 'app_status').not.toContain('app_status');
  expect(COMMANDS, 'add_source_inspect').toContain('add_source_inspect');
  expect(ALLOWED_WHILE_LOCKED, 'add_source_inspect').not.toContain('add_source_inspect');
  // The Validate door's one local read (WI-1131, the explicitly selected
  // folder or `.cue` file over the same live-read path): registered beside
  // the reads, never answered while locked.
  expect(COMMANDS, 'app_validate').toContain('app_validate');
  expect(ALLOWED_WHILE_LOCKED, 'app_validate').not.toContain('app_validate');
  expect(COMMANDS, 'op_start_app_logs').toContain('op_start_app_logs');
  expect(ALLOWED_WHILE_LOCKED, 'op_start_app_logs').not.toContain('op_start_app_logs');
  expect(COMMANDS, 'op_start_app_open').toContain('op_start_app_open');
  expect(ALLOWED_WHILE_LOCKED, 'op_start_app_open').not.toContain('op_start_app_open');
  // The Add wizard's registration prepare (WI-1085, the same operation
  // lifecycle): the exact editable form rides as `args`, the typed answer
  // holds the bounded review the page confirms once — registered beside the
  // reads, never answered while locked.
  expect(COMMANDS, 'op_start_app_add_prepare').toContain('op_start_app_add_prepare');
  expect(ALLOWED_WHILE_LOCKED, 'op_start_app_add_prepare').not.toContain(
    'op_start_app_add_prepare',
  );
  // The Add wizard's LOCAL Generate surface (WI-1089): the one shared
  // detection beside the registry's closed choices, and the local manifest
  // preparation holding the reviewed Generate plan the page confirms once —
  // both unlocked-only, answered about a folder, never a cluster.
  expect(COMMANDS, 'add_scaffold_suggest').toContain('add_scaffold_suggest');
  expect(ALLOWED_WHILE_LOCKED, 'add_scaffold_suggest').not.toContain('add_scaffold_suggest');
  expect(COMMANDS, 'add_scaffold_prepare').toContain('add_scaffold_prepare');
  expect(ALLOWED_WHILE_LOCKED, 'add_scaffold_prepare').not.toContain('add_scaffold_prepare');
  // The STANDALONE scaffold's prepare (WI-1134, the existing held-plan
  // lifecycle): the explicitly chosen folder, the closed Create/Replace
  // intent and the runtime/name/namespace/needs choices ride as `args`, the
  // typed answer holds the BOUNDED review the page confirms once — the
  // standalone result or partial outcome preserved through opExecute —
  // registered beside the reads, never answered while locked, and a separate
  // door from the Add wizard's LOCAL Generate surface beside it.
  expect(COMMANDS, 'scaffold_prepare').toContain('scaffold_prepare');
  expect(ALLOWED_WHILE_LOCKED, 'scaffold_prepare').not.toContain('scaffold_prepare');
  // The Remove confirmation's prepare (WI-1099, the same operation
  // lifecycle): the four user-facing choices ride as `args` (explicit
  // retention required), the typed answer holds the DESTRUCTIVE review the
  // page confirms once — registered beside the reads, never answered while
  // locked.
  expect(COMMANDS, 'op_start_app_remove_prepare').toContain('op_start_app_remove_prepare');
  expect(ALLOWED_WHILE_LOCKED, 'op_start_app_remove_prepare').not.toContain(
    'op_start_app_remove_prepare',
  );
  // The Restart confirmation's prepare (WI-1110, the same operation
  // lifecycle): the three user-facing choices ride as `args` (the
  // every-vs-one scope REQUIRED, never defaulted), the typed answer holds
  // the BOUNDED review the page confirms once — no destructive gesture —
  // registered beside the reads, never answered while locked.
  expect(COMMANDS, 'op_start_app_restart_prepare').toContain('op_start_app_restart_prepare');
  expect(ALLOWED_WHILE_LOCKED, 'op_start_app_restart_prepare').not.toContain(
    'op_start_app_restart_prepare',
  );
  expect(COMMANDS, 'op_start_app_rotate_credentials_prepare').toContain(
    'op_start_app_rotate_credentials_prepare',
  );
  expect(ALLOWED_WHILE_LOCKED, 'op_start_app_rotate_credentials_prepare').not.toContain(
    'op_start_app_rotate_credentials_prepare',
  );
  // The Rollback confirmation's prepare (WI-1116, the same operation
  // lifecycle): the four user-facing choices ride as `args` (both closed
  // choices REQUIRED, never defaulted), the typed answer holds the BOUNDED
  // review the page confirms once — no destructive gesture — registered
  // beside the reads, never answered while locked.
  expect(COMMANDS, 'op_start_app_rollback_prepare').toContain('op_start_app_rollback_prepare');
  expect(ALLOWED_WHILE_LOCKED, 'op_start_app_rollback_prepare').not.toContain(
    'op_start_app_rollback_prepare',
  );
  // The Unpin confirmation's prepare (WI-1123, the same operation
  // lifecycle): the three user-facing choices ride as `args` (the
  // workload REQUIRED, never defaulted), the typed answer holds the
  // BOUNDED release review the page confirms once — no destructive
  // gesture — while the measured no-op and every refusal hold nothing
  // runnable; registered beside the reads, never answered while locked.
  expect(COMMANDS, 'op_start_app_unpin_prepare').toContain('op_start_app_unpin_prepare');
  expect(ALLOWED_WHILE_LOCKED, 'op_start_app_unpin_prepare').not.toContain(
    'op_start_app_unpin_prepare',
  );
  expect(COMMANDS, 'op_start_migration_approve_prepare').toContain(
    'op_start_migration_approve_prepare',
  );
  expect(ALLOWED_WHILE_LOCKED, 'op_start_migration_approve_prepare').not.toContain(
    'op_start_migration_approve_prepare',
  );
  expect(COMMANDS, 'op_start_migration_reject_prepare').toContain(
    'op_start_migration_reject_prepare',
  );
  expect(ALLOWED_WHILE_LOCKED, 'op_start_migration_reject_prepare').not.toContain(
    'op_start_migration_reject_prepare',
  );
  for (const cmd of [
    'data_db_list',
    'data_db_status',
    'op_start_db_create_prepare',
    'op_start_db_remove_prepare',
    'data_volume_list',
    'data_volume_status',
    'op_start_volume_create_prepare',
    'op_start_volume_remove_prepare',
    'data_secret_list',
    'op_start_secret_seal_prepare',
    'op_start_secret_remove_prepare',
    'data_repo_creds_list',
    'data_repo_creds_show',
    'op_start_repo_creds_add_prepare',
    'op_start_repo_creds_rotate_prepare',
    'op_start_repo_creds_remove_prepare',
    'network_ip',
    'network_domains_list',
    'network_egress_show',
    'op_start_domain_add_prepare',
    'op_start_domain_remove_prepare',
    'op_start_cert_import_prepare',
    'op_start_firewall_toggle_prepare',
    'op_start_egress_set_prepare',
    'op_start_platform_recheck',
    'op_start_platform_upgrade_prepare',
    'op_start_platform_freeze_prepare',
    'op_start_platform_unfreeze_prepare',
    'op_start_platform_rescue_prepare',
    'op_start_platform_autoscale_set_prepare',
    'op_start_platform_env_set_prepare',
    'backup_status',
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
  ] as const) {
    expect(COMMANDS, cmd).toContain(cmd);
    expect(ALLOWED_WHILE_LOCKED, cmd).not.toContain(cmd);
  }
});

// --- Compile-only witnesses. Type facts, erased before any run: the project's own
// `tsc --noEmit` is the proof, a passing `bun test` says nothing about them.

export type Equal<X, Y> =
  (<T>() => T extends X ? 1 : 2) extends <T>() => T extends Y ? 1 : 2 ? true : false;
export type Expect<T extends true> = T;

export type D5ApiHasExactlyTheTenFutureMethods = Expect<
  Equal<
    keyof D5Api,
    | 'clusterStatus'
    | 'clusterTop'
    | 'platformShow'
    | 'readCancel'
    | 'opStartNodeStatus'
    | 'notifierInfo'
    | 'notifierSetTarget'
    | 'inboxList'
    | 'inboxMark'
    | 'inboxMarkAllRead'
  >
>;

export type ClusterStatusTakesTargetAndReadId = Expect<
  Equal<Parameters<D5Api['clusterStatus']>, [target: string, readId: ReadId]>
>;
export type ClusterStatusAnswersTheStatusRead = Expect<
  Equal<ReturnType<D5Api['clusterStatus']>, Promise<LiveRead<StatusReport>>>
>;
export type ClusterTopTakesTargetAndReadId = Expect<
  Equal<Parameters<D5Api['clusterTop']>, [target: string, readId: ReadId]>
>;
export type ClusterTopAnswersTheTopRead = Expect<
  Equal<ReturnType<D5Api['clusterTop']>, Promise<LiveRead<TopRead>>>
>;
export type PlatformShowTakesTargetAndReadId = Expect<
  Equal<Parameters<D5Api['platformShow']>, [target: string, readId: ReadId]>
>;
export type PlatformShowAnswersThePlatformRead = Expect<
  Equal<ReturnType<D5Api['platformShow']>, Promise<LiveRead<PlatformReport>>>
>;
export type ReadCancelTakesReadId = Expect<
  Equal<Parameters<D5Api['readCancel']>, [readId: ReadId]>
>;
export type ReadCancelAnswersNothing = Expect<
  Equal<ReturnType<D5Api['readCancel']>, Promise<void>>
>;
export type OpStartNodeStatusTakesTarget = Expect<
  Equal<Parameters<D5Api['opStartNodeStatus']>, [target: string]>
>;
export type OpStartNodeStatusAnswersOpId = Expect<
  Equal<ReturnType<D5Api['opStartNodeStatus']>, Promise<OpId>>
>;
export type NotifierInfoTakesNothing = Expect<Equal<Parameters<D5Api['notifierInfo']>, []>>;
export type NotifierInfoAnswersTheNotifier = Expect<
  Equal<ReturnType<D5Api['notifierInfo']>, Promise<NotifierInfo>>
>;
export type NotifierSetTargetTakesTargetAndEnabled = Expect<
  Equal<Parameters<D5Api['notifierSetTarget']>, [target: string, enabled: boolean]>
>;
export type NotifierSetTargetAnswersNothing = Expect<
  Equal<ReturnType<D5Api['notifierSetTarget']>, Promise<void>>
>;
export type InboxListTakesNothing = Expect<Equal<Parameters<D5Api['inboxList']>, []>>;
export type InboxListAnswersItems = Expect<
  Equal<ReturnType<D5Api['inboxList']>, Promise<InboxItem[]>>
>;
export type InboxMarkTakesIdsAndRead = Expect<
  Equal<Parameters<D5Api['inboxMark']>, [ids: InboxId[], read: boolean]>
>;
export type InboxMarkAnswersNothing = Expect<Equal<ReturnType<D5Api['inboxMark']>, Promise<void>>>;
export type InboxMarkAllReadTakesNothing = Expect<Equal<Parameters<D5Api['inboxMarkAllRead']>, []>>;
export type InboxMarkAllReadAnswersNothing = Expect<
  Equal<ReturnType<D5Api['inboxMarkAllRead']>, Promise<void>>
>;

export type GeneratedReadIdsAreBareNumbers = Expect<Equal<ReadId, number>>;
export type GeneratedInboxIdsAreBareStrings = Expect<Equal<InboxId, string>>;
export type GeneratedOpIdsAreBareNumbers = Expect<Equal<OpId, number>>;

export type D5EventKeysAreTheFourDormantNames = Expect<
  Equal<
    keyof D5EventPayloads,
    typeof PULSE_CHANGED | typeof INBOX_CHANGED | typeof WINDOW_VISIBILITY | typeof NAVIGATE
  >
>;
export type PulseHintCarriesNoSnapshot = Expect<Equal<D5EventPayloads[typeof PULSE_CHANGED], void>>;
export type InboxHintCarriesNoSnapshot = Expect<Equal<D5EventPayloads[typeof INBOX_CHANGED], void>>;
export type WindowVisibilityPayloadIsTyped = Expect<
  Equal<D5EventPayloads[typeof WINDOW_VISIBILITY], WindowVisibility>
>;
export type NavigatePayloadIsTyped = Expect<Equal<D5EventPayloads[typeof NAVIGATE], Navigate>>;

// --- Cold negative witnesses: never invoked, imported by nothing that runs. Each directive
// silences exactly one error the frozen surface must keep raising; loosening the surface turns
// the directive unused, and `tsc --noEmit` then fails with TS2578.

export const probeOldTopReportInnerResult = (api: D5Api): Promise<LiveRead<TopReport>> =>
  // @ts-expect-error clusterTop answers LiveRead<TopRead>; the old inner TopReport read is gone
  api.clusterTop('fixture-prod', 1);

export const probeMissingMember = (partial: Omit<D5Api, 'clusterStatus'>): D5Api =>
  // @ts-expect-error a D5Api without clusterStatus is not a D5Api
  partial;

export const probeInboxListExtraArg = (api: D5Api): Promise<InboxItem[]> =>
  // @ts-expect-error inboxList takes no target or filter argument
  api.inboxList('fixture-prod');

export const probeInboxMarkAllReadExtraArg = (api: D5Api): Promise<void> =>
  // @ts-expect-error inboxMarkAllRead takes no target argument
  api.inboxMarkAllRead('fixture-prod');

export const probeStringReadId = (api: D5Api): Promise<void> =>
  // @ts-expect-error a ReadId is a bare number, never a string
  api.readCancel('read-1');

export const probeNumericInboxIds = (api: D5Api): Promise<void> =>
  // @ts-expect-error an InboxId is a bare string, never a number
  api.inboxMark([1, 2], true);

export const probePulseSnapshot = (info: NotifierInfo): void => {
  // @ts-expect-error the pulse hint stays a hint: no pushed snapshot payload
  const hint: D5EventPayloads[typeof PULSE_CHANGED] = info;
  void hint;
};

export const probeInboxSnapshot = (items: InboxItem[]): void => {
  // @ts-expect-error the inbox hint stays a hint: no pushed snapshot payload
  const hint: D5EventPayloads[typeof INBOX_CHANGED] = items;
  void hint;
};
