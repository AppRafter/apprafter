// SPDX-License-Identifier: FSL-1.1-Apache-2.0
import { afterEach, beforeEach, describe, expect, test } from 'bun:test';
import { Channel } from '@tauri-apps/api/core';
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks';
import { settleIpc } from '../test/settle';
import * as api from './api';
import { COMMANDS } from './generated/commands';
import { DESKTOP_ERROR_CODES } from './generated/errors';
import type { OpEvent } from './generated/OpEvent';
import type { Settings } from './generated/Settings';
import type { TargetAddArgs } from './generated/TargetAddArgs';
import type { UiError } from './generated/UiError';

const SETTINGS: Settings = {
  version: 1,
  theme: 'dark',
  lockEnabled: true,
  lockOnStart: true,
  lockOnSleep: true,
  hello: true,
  autoLock: '10',
  refresh: '5',
  pauseHidden: true,
  osNotify: true,
  trayBadge: true,
  closeToTray: true,
};

/** What the add wizard sends: the token by its draft, never the token. */
const ADD_ARGS: TargetAddArgs = {
  name: 'lab-2',
  provider: 'hetzner-cloud',
  draftId: 3,
  sshKey: null,
  region: 'nbg1',
  tier: 'solo',
  serverType: 'cx22',
  clusterName: null,
};

let calls: { cmd: string; args: unknown }[];
let answer: (cmd: string) => unknown;

beforeEach(() => {
  calls = [];
  answer = () => null;
  mockIPC((cmd, args) => {
    calls.push({ cmd, args });
    return answer(cmd);
  });
});

afterEach(async () => {
  await settleIpc();
  clearMocks();
});

test('API_COMMANDS is exactly the commands Rust registers', () => {
  expect(new Set(api.API_COMMANDS).size).toBe(api.API_COMMANDS.length);
  expect([...api.API_COMMANDS].sort()).toEqual([...COMMANDS].sort());
});

describe('each function sends its command with camelCase arguments', () => {
  // Built after beforeEach installed the mock: a Channel registers its callback through it.
  const cases = (
    channel: Channel<OpEvent>,
  ): Record<string, [() => Promise<unknown>, string, unknown]> => ({
    appInfo: [() => api.appInfo(), 'app_info', {}],
    settingsGet: [() => api.settingsGet(), 'settings_get', {}],
    settingsSet: [() => api.settingsSet(SETTINGS), 'settings_set', { settings: SETTINGS }],
    lockStatus: [() => api.lockStatus(), 'lock_status', {}],
    lockNow: [() => api.lockNow(), 'lock_now', {}],
    unlock: [() => api.unlock(), 'unlock', {}],
    unlockWithPassword: [
      () => api.unlockWithPassword('open sesame'),
      'unlock_with_password',
      { password: 'open sesame' },
    ],
    activity: [() => api.activity(), 'activity', {}],
    quit: [() => api.quit(), 'quit', {}],
    opList: [() => api.opList(), 'op_list', {}],
    opSubscribe: [() => api.opSubscribe(7, channel), 'op_subscribe', { opId: 7, onEvent: channel }],
    opUnsubscribe: [() => api.opUnsubscribe(7, 3), 'op_unsubscribe', { opId: 7, subscription: 3 }],
    opCancel: [() => api.opCancel(7), 'op_cancel', { opId: 7 }],
    opDiscard: [() => api.opDiscard(7), 'op_discard', { opId: 7 }],
    opExecute: [() => api.opExecute(7, channel), 'op_execute', { opId: 7, onEvent: channel }],
    windowReady: [() => api.windowReady(), 'window_ready', {}],
    themeApply: [() => api.themeApply('system'), 'theme_apply', { theme: 'system' }],
    targetList: [() => api.targetList(), 'target_list', {}],
    targetShow: [() => api.targetShow('prod-eu'), 'target_show', { name: 'prod-eu' }],
    sshKeyCandidates: [() => api.sshKeyCandidates(), 'ssh_key_candidates', {}],
    sshKeyInspect: [
      () => api.sshKeyInspect('~/.ssh/id_ed25519.pub'),
      'ssh_key_inspect',
      { path: '~/.ssh/id_ed25519.pub' },
    ],
    toolchainStatus: [() => api.toolchainStatus(), 'toolchain_status', {}],
    whoami: [() => api.whoami(), 'whoami', {}],
    opStartVerifyToken: [
      () => api.opStartVerifyToken('hetzner-cloud', 'not-a-real-token'),
      'op_start_verify_token',
      { provider: 'hetzner-cloud', token: 'not-a-real-token' },
    ],
    opStartMachineCatalogue: [
      () => api.opStartMachineCatalogue({ kind: 'draft', draftId: 3 }),
      'op_start_machine_catalogue',
      { source: { kind: 'draft', draftId: 3 } },
    ],
    opStartRegionLatencies: [
      () => api.opStartRegionLatencies(['nbg1', 'hel1']),
      'op_start_region_latencies',
      { regions: ['nbg1', 'hel1'] },
    ],
    opStartDoctor: [() => api.opStartDoctor('prod-eu'), 'op_start_doctor', { target: 'prod-eu' }],
    opStartWhoami: [() => api.opStartWhoami(), 'op_start_whoami', {}],
    opPlanTargetAdd: [
      () => api.opPlanTargetAdd(ADD_ARGS),
      'op_plan_target_add',
      { args: ADD_ARGS },
    ],
    // The SSH key row's call: no token, sent as null (Rust's Option), not left out.
    opPlanTargetRenew: [
      () => api.opPlanTargetRenew('prod-eu', null, '/home/alex/.ssh/work.pub'),
      'op_plan_target_renew',
      { name: 'prod-eu', token: null, sshKey: '/home/alex/.ssh/work.pub' },
    ],
    opPlanTargetUse: [
      () => api.opPlanTargetUse('prod-eu'),
      'op_plan_target_use',
      { name: 'prod-eu' },
    ],
    opPlanTargetRename: [
      () => api.opPlanTargetRename('prod-eu', 'prod-us'),
      'op_plan_target_rename',
      { from: 'prod-eu', to: 'prod-us' },
    ],
    opPlanTargetRemove: [
      () => api.opPlanTargetRemove('prod-eu'),
      'op_plan_target_remove',
      { name: 'prod-eu' },
    ],
    opPlanTargetMachine: [
      () => api.opPlanTargetMachine('lab', 'cx32', null),
      'op_plan_target_machine',
      { name: 'lab', sku: 'cx32', region: null },
    ],
    targetDraftDiscard: [() => api.targetDraftDiscard(3), 'target_draft_discard', { draftId: 3 }],
    lockInfo: [() => api.lockInfo(), 'lock_info', {}],
    lockOnWays: [() => api.lockOnWays(), 'lock_on_ways', {}],
    opPlanLockOn: [
      () => api.opPlanLockOn('lock_password', 'a lock password', null),
      'op_plan_lock_on',
      { way: 'lock_password', secret: 'a lock password', timeoutMinutes: null },
    ],
    opConfirmRecoveryKey: [
      () => api.opConfirmRecoveryKey(7, 'typed'),
      'op_confirm_recovery_key',
      { opId: 7, typed: 'typed' },
    ],
    copyRecoveryKey: [() => api.copyRecoveryKey(7), 'copy_recovery_key', { opId: 7 }],
    opRecoveryKeySaved: [() => api.opRecoveryKeySaved(7), 'op_recovery_key_saved', { opId: 7 }],
    opPlanLockFinish: [
      () => api.opPlanLockFinish('a lock password', 'a key'),
      'op_plan_lock_finish',
      { password: 'a lock password', recovery: 'a key' },
    ],
    opPlanLockOff: [() => api.opPlanLockOff(), 'op_plan_lock_off', {}],
    opPlanSlotRemove: [
      () => api.opPlanSlotRemove('1a2b3c4d'),
      'op_plan_slot_remove',
      { given: '1a2b3c4d' },
    ],
    opPlanSlotAdd: [() => api.opPlanSlotAdd('password'), 'op_plan_slot_add', { kind: 'password' }],
    opSlotMaterial: [
      () => api.opSlotMaterial(7, 'secret'),
      'op_slot_material',
      { opId: 7, secret: 'secret' },
    ],
    opPlanRekey: [() => api.opPlanRekey(), 'op_plan_rekey', {}],
    opPlanRecovery: [() => api.opPlanRecovery(), 'op_plan_recovery', {}],
    opKeyChangeOpen: [
      () => api.opKeyChangeOpen(8, 'store secret'),
      'op_key_change_open',
      { opId: 8, typed: 'store secret' },
    ],
    opKeyChangeAnswer: [
      () => api.opKeyChangeAnswer(8, 'answer'),
      'op_key_change_answer',
      { opId: 8, typed: 'answer' },
    ],
    clusterStatus: [
      () => api.clusterStatus('prod-eu', 7),
      'cluster_status',
      { target: 'prod-eu', readId: 7 },
    ],
    clusterTop: [
      () => api.clusterTop('prod-eu', 8),
      'cluster_top',
      { target: 'prod-eu', readId: 8 },
    ],
    platformShow: [
      () => api.platformShow('prod-eu', 9),
      'platform_show',
      { target: 'prod-eu', readId: 9 },
    ],
    appList: [
      () => api.appList('prod-eu', undefined, undefined, undefined, 10),
      'app_list',
      { target: 'prod-eu', readId: 10 },
    ],
    appStatus: [
      () => api.appStatus('prod-eu', 'web-prod', 'web', undefined, undefined, undefined, 11),
      'app_status',
      { target: 'prod-eu', registration: 'web-prod', workload: 'web', readId: 11 },
    ],
    addSourceInspect: [
      () => api.addSourceInspect('/picked/repo', 'origin', 12),
      'add_source_inspect',
      { path: '/picked/repo', remote: 'origin', readId: 12 },
    ],
    appAddHints: [
      () => api.appAddHints('prod-eu', 42),
      'app_add_hints',
      { target: 'prod-eu', readId: 42 },
    ],
    appValidate: [
      () => api.appValidate('/picked/landing', 13),
      'app_validate',
      { path: '/picked/landing', readId: 13 },
    ],
    migrationPlans: [
      () => api.migrationPlans('prod-eu', 901),
      'migration_plans',
      { target: 'prod-eu', readId: 901 },
    ],
    migrationPlan: [
      () => api.migrationPlan('prod-eu', 'shop', 'shop-1', 902),
      'migration_plan',
      { target: 'prod-eu', namespace: 'shop', name: 'shop-1', readId: 902 },
    ],
    dataDbList: [
      () => api.dataDbList('prod-eu', 903),
      'data_db_list',
      { target: 'prod-eu', readId: 903 },
    ],
    dataDbStatus: [
      () => api.dataDbStatus('prod-eu', 'shop', 'orders-db', 904),
      'data_db_status',
      { target: 'prod-eu', namespace: 'shop', name: 'orders-db', readId: 904 },
    ],
    dataVolumeList: [
      () => api.dataVolumeList('prod-eu', 905),
      'data_volume_list',
      { target: 'prod-eu', readId: 905 },
    ],
    dataVolumeStatus: [
      () => api.dataVolumeStatus('prod-eu', 'media', 'uploads', 906),
      'data_volume_status',
      { target: 'prod-eu', namespace: 'media', name: 'uploads', readId: 906 },
    ],
    dataSecretList: [
      () => api.dataSecretList('prod-eu', 907),
      'data_secret_list',
      { target: 'prod-eu', readId: 907 },
    ],
    dataRepoCredsList: [
      () => api.dataRepoCredsList('prod-eu', 908),
      'data_repo_creds_list',
      { target: 'prod-eu', readId: 908 },
    ],
    dataRepoCredsShow: [
      () => api.dataRepoCredsShow('prod-eu', 'gh-acme', 909),
      'data_repo_creds_show',
      { target: 'prod-eu', name: 'gh-acme', readId: 909 },
    ],
    networkIp: [
      () => api.networkIp('prod-eu', 910),
      'network_ip',
      { target: 'prod-eu', readId: 910 },
    ],
    networkDomainsList: [
      () => api.networkDomainsList('prod-eu', 911),
      'network_domains_list',
      { target: 'prod-eu', readId: 911 },
    ],
    networkEgressShow: [
      () => api.networkEgressShow('prod-eu', 912),
      'network_egress_show',
      { target: 'prod-eu', readId: 912 },
    ],
    backupStatus: [
      () => api.backupStatus('prod-eu', 913),
      'backup_status',
      { target: 'prod-eu', readId: 913 },
    ],
    readCancel: [() => api.readCancel(7), 'read_cancel', { readId: 7 }],
    opStartNodeStatus: [
      () => api.opStartNodeStatus('prod-eu'),
      'op_start_node_status',
      { target: 'prod-eu' },
    ],
    opStartAppLogs: [
      () =>
        api.opStartAppLogs({
          target: 'prod-eu',
          registration: 'web-prod',
          workload: 'web',
          pod: null,
          follow: true,
          tail: 100,
          container: null,
        }),
      'op_start_app_logs',
      {
        target: 'prod-eu',
        registration: 'web-prod',
        workload: 'web',
        pod: null,
        follow: true,
        tail: 100,
        container: null,
      },
    ],
    opStartAppOpen: [
      () =>
        api.opStartAppOpen({
          target: 'prod-eu',
          registration: 'web-prod',
          workload: 'web',
          containerPort: null,
          localPort: 8080,
          ack: { sync: 'Synced', health: 'Degraded' },
          openBrowser: true,
        }),
      'op_start_app_open',
      {
        target: 'prod-eu',
        registration: 'web-prod',
        workload: 'web',
        containerPort: null,
        localPort: 8080,
        ack: { sync: 'Synced', health: 'Degraded' },
        openBrowser: true,
      },
    ],
    opStartAppAddPrepare: [
      () =>
        api.opStartAppAddPrepare({
          target: 'prod-eu',
          repoUrl: 'git@git.example.com:org/web.git',
          revision: 'main',
          directory: 'apps/web',
          logicalName: 'web',
          project: 'apps',
          namespace: 'web-prod-ns',
          env: 'prod',
          gate: 'present',
          skipGitCheck: false,
        }),
      'op_start_app_add_prepare',
      {
        args: {
          target: 'prod-eu',
          repoUrl: 'git@git.example.com:org/web.git',
          revision: 'main',
          directory: 'apps/web',
          logicalName: 'web',
          project: 'apps',
          namespace: 'web-prod-ns',
          env: 'prod',
          gate: 'present',
          skipGitCheck: false,
        },
      },
    ],
    opStartAppRemovePrepare: [
      () =>
        api.opStartAppRemovePrepare({
          target: 'prod-eu',
          registration: 'web-prod',
          scope: 'this_registration',
          keepData: false,
        }),
      'op_start_app_remove_prepare',
      {
        args: {
          target: 'prod-eu',
          registration: 'web-prod',
          scope: 'this_registration',
          keepData: false,
        },
      },
    ],
    opStartAppRestartPrepare: [
      () =>
        api.opStartAppRestartPrepare({
          target: 'prod-eu',
          registration: 'web-prod',
          scope: { scope: 'one', workload: 'web' },
        }),
      'op_start_app_restart_prepare',
      {
        args: {
          target: 'prod-eu',
          registration: 'web-prod',
          scope: { scope: 'one', workload: 'web' },
        },
      },
    ],
    opStartAppRotateCredentialsPrepare: [
      () =>
        api.opStartAppRotateCredentialsPrepare({
          target: 'prod-eu',
          registration: 'web-prod',
          claim: 'pg',
        }),
      'op_start_app_rotate_credentials_prepare',
      {
        args: {
          target: 'prod-eu',
          registration: 'web-prod',
          claim: 'pg',
        },
      },
    ],
    opStartAppRollbackPrepare: [
      () =>
        api.opStartAppRollbackPrepare({
          target: 'prod-eu',
          registration: 'web-prod',
          scope: { scope: 'registration' },
          destination: { to: 'explicit', value: 'v1.2.2' },
        }),
      'op_start_app_rollback_prepare',
      {
        args: {
          target: 'prod-eu',
          registration: 'web-prod',
          scope: { scope: 'registration' },
          destination: { to: 'explicit', value: 'v1.2.2' },
        },
      },
    ],
    opStartAppUnpinPrepare: [
      () =>
        api.opStartAppUnpinPrepare({
          target: 'prod-eu',
          registration: 'api-prod',
          workload: 'api',
        }),
      'op_start_app_unpin_prepare',
      {
        args: {
          target: 'prod-eu',
          registration: 'api-prod',
          workload: 'api',
        },
      },
    ],
    opStartMigrationApprovePrepare: [
      () =>
        api.opStartMigrationApprovePrepare({
          target: 'prod-eu',
          namespace: 'shop',
          name: 'shop-1',
        }),
      'op_start_migration_approve_prepare',
      {
        args: {
          target: 'prod-eu',
          namespace: 'shop',
          name: 'shop-1',
        },
      },
    ],
    opStartMigrationRejectPrepare: [
      () =>
        api.opStartMigrationRejectPrepare({
          target: 'prod-eu',
          namespace: 'apprafter-system',
          name: 'platform-bump',
        }),
      'op_start_migration_reject_prepare',
      {
        args: {
          target: 'prod-eu',
          namespace: 'apprafter-system',
          name: 'platform-bump',
        },
      },
    ],
    opStartDbCreatePrepare: [
      () =>
        api.opStartDbCreatePrepare({
          target: 'prod-eu',
          name: 'orders-db',
          namespace: 'shop',
          dbType: 'pg',
          size: 'small',
          extensions: ['pgvector'],
          persistent: false,
        }),
      'op_start_db_create_prepare',
      {
        args: {
          target: 'prod-eu',
          name: 'orders-db',
          namespace: 'shop',
          dbType: 'pg',
          size: 'small',
          extensions: ['pgvector'],
          persistent: false,
        },
      },
    ],
    opStartDbRemovePrepare: [
      () =>
        api.opStartDbRemovePrepare({
          target: 'prod-eu',
          namespace: 'shop',
          name: 'orders-db',
        }),
      'op_start_db_remove_prepare',
      {
        args: {
          target: 'prod-eu',
          namespace: 'shop',
          name: 'orders-db',
        },
      },
    ],
    opStartVolumeCreatePrepare: [
      () =>
        api.opStartVolumeCreatePrepare({
          target: 'prod-eu',
          name: 'uploads',
          namespace: 'media',
          size: '10Gi',
        }),
      'op_start_volume_create_prepare',
      {
        args: {
          target: 'prod-eu',
          name: 'uploads',
          namespace: 'media',
          size: '10Gi',
        },
      },
    ],
    opStartVolumeRemovePrepare: [
      () =>
        api.opStartVolumeRemovePrepare({
          target: 'prod-eu',
          namespace: 'media',
          name: 'uploads',
        }),
      'op_start_volume_remove_prepare',
      {
        args: {
          target: 'prod-eu',
          namespace: 'media',
          name: 'uploads',
        },
      },
    ],
    opStartSecretSealPrepare: [
      () =>
        api.opStartSecretSealPrepare({
          target: 'prod-eu',
          namespace: 'shop',
          name: 'app-env',
          entries: [{ key: 'API_KEY', value: 'value-placeholder' }],
          createNamespace: false,
        }),
      'op_start_secret_seal_prepare',
      {
        args: {
          target: 'prod-eu',
          namespace: 'shop',
          name: 'app-env',
          entries: [{ key: 'API_KEY', value: 'value-placeholder' }],
          createNamespace: false,
        },
      },
    ],
    opStartSecretRemovePrepare: [
      () =>
        api.opStartSecretRemovePrepare({
          target: 'prod-eu',
          namespace: 'shop',
          name: 'app-env',
        }),
      'op_start_secret_remove_prepare',
      {
        args: {
          target: 'prod-eu',
          namespace: 'shop',
          name: 'app-env',
        },
      },
    ],
    opStartRepoCredsAddPrepare: [
      () =>
        api.opStartRepoCredsAddPrepare(
          {
            target: 'prod-eu',
            name: 'gh-acme',
            urlPrefix: 'https://github.com/acme',
            authType: 'pat',
            username: 'git',
            skipValidation: false,
          },
          'token-placeholder-value',
        ),
      'op_start_repo_creds_add_prepare',
      {
        args: {
          target: 'prod-eu',
          name: 'gh-acme',
          urlPrefix: 'https://github.com/acme',
          authType: 'pat',
          username: 'git',
          skipValidation: false,
        },
        token: 'token-placeholder-value',
      },
    ],
    opStartRepoCredsRotatePrepare: [
      () =>
        api.opStartRepoCredsRotatePrepare(
          {
            target: 'prod-eu',
            name: 'gh-acme',
            skipValidation: true,
          },
          'rotated-token-placeholder',
        ),
      'op_start_repo_creds_rotate_prepare',
      {
        args: {
          target: 'prod-eu',
          name: 'gh-acme',
          skipValidation: true,
        },
        token: 'rotated-token-placeholder',
      },
    ],
    opStartRepoCredsRemovePrepare: [
      () =>
        api.opStartRepoCredsRemovePrepare({
          target: 'prod-eu',
          name: 'gh-acme',
          force: false,
        }),
      'op_start_repo_creds_remove_prepare',
      {
        args: {
          target: 'prod-eu',
          name: 'gh-acme',
          force: false,
        },
      },
    ],
    opStartDomainAddPrepare: [
      () =>
        api.opStartDomainAddPrepare({
          target: 'prod-eu',
          domain: 'apps.example.com',
          cert: 'origin-tls',
          addedBy: null,
        }),
      'op_start_domain_add_prepare',
      {
        args: {
          target: 'prod-eu',
          domain: 'apps.example.com',
          cert: 'origin-tls',
          addedBy: null,
        },
      },
    ],
    opStartDomainRemovePrepare: [
      () =>
        api.opStartDomainRemovePrepare({
          target: 'prod-eu',
          domain: 'apps.example.com',
          force: false,
        }),
      'op_start_domain_remove_prepare',
      {
        args: {
          target: 'prod-eu',
          domain: 'apps.example.com',
          force: false,
        },
      },
    ],
    opStartCertImportPrepare: [
      () =>
        api.opStartCertImportPrepare(
          {
            target: 'prod-eu',
            name: 'origin-tls',
            namespace: 'apprafter-system',
            replace: false,
          },
          'CERT-PEM',
          'KEY-PEM',
        ),
      'op_start_cert_import_prepare',
      {
        args: {
          target: 'prod-eu',
          name: 'origin-tls',
          namespace: 'apprafter-system',
          replace: false,
        },
        certPem: 'CERT-PEM',
        keyPem: 'KEY-PEM',
      },
    ],
    opStartFirewallTogglePrepare: [
      () =>
        api.opStartFirewallTogglePrepare({
          target: 'prod-eu',
          enable: true,
        }),
      'op_start_firewall_toggle_prepare',
      {
        args: {
          target: 'prod-eu',
          enable: true,
        },
      },
    ],
    opStartEgressSetPrepare: [
      () =>
        api.opStartEgressSetPrepare({
          target: 'prod-eu',
          profile: 'strict',
        }),
      'op_start_egress_set_prepare',
      {
        args: {
          target: 'prod-eu',
          profile: 'strict',
        },
      },
    ],
    opStartPlatformRecheck: [
      () =>
        api.opStartPlatformRecheck({
          target: 'prod-eu',
        }),
      'op_start_platform_recheck',
      { args: { target: 'prod-eu' } },
    ],
    opStartPlatformUpgradePrepare: [
      () =>
        api.opStartPlatformUpgradePrepare({
          target: 'prod-eu',
          to: '0.2.90',
          cached: false,
        }),
      'op_start_platform_upgrade_prepare',
      {
        args: {
          target: 'prod-eu',
          to: '0.2.90',
          cached: false,
        },
      },
    ],
    opStartPlatformFreezePrepare: [
      () =>
        api.opStartPlatformFreezePrepare({
          target: 'prod-eu',
          component: 'cilium',
          version: null,
        }),
      'op_start_platform_freeze_prepare',
      {
        args: {
          target: 'prod-eu',
          component: 'cilium',
          version: null,
        },
      },
    ],
    opStartPlatformUnfreezePrepare: [
      () =>
        api.opStartPlatformUnfreezePrepare({
          target: 'prod-eu',
          component: 'cilium',
        }),
      'op_start_platform_unfreeze_prepare',
      {
        args: {
          target: 'prod-eu',
          component: 'cilium',
        },
      },
    ],
    opStartPlatformRescuePrepare: [
      () =>
        api.opStartPlatformRescuePrepare({
          target: 'prod-eu',
        }),
      'op_start_platform_rescue_prepare',
      {
        args: {
          target: 'prod-eu',
        },
      },
    ],
    opStartPlatformAutoscaleSetPrepare: [
      () =>
        api.opStartPlatformAutoscaleSetPrepare({
          target: 'prod-eu',
          mode: 'up-only',
        }),
      'op_start_platform_autoscale_set_prepare',
      {
        args: {
          target: 'prod-eu',
          mode: 'up-only',
        },
      },
    ],
    opStartPlatformEnvSetPrepare: [
      () =>
        api.opStartPlatformEnvSetPrepare({
          target: 'prod-eu',
          env: 'staging',
        }),
      'op_start_platform_env_set_prepare',
      {
        args: {
          target: 'prod-eu',
          env: 'staging',
        },
      },
    ],
    opStartBackupList: [
      () =>
        api.opStartBackupList({
          target: 'prod-eu',
          source: { kind: 'cluster' },
          details: false,
          allClusters: false,
        }),
      'op_start_backup_list',
      {
        args: {
          target: 'prod-eu',
          source: { kind: 'cluster' },
          details: false,
          allClusters: false,
        },
        creds: null,
      },
    ],
    opStartBackupShow: [
      () =>
        api.opStartBackupShow({
          target: 'prod-eu',
          source: { kind: 'cluster' },
          snapshot: null,
        }),
      'op_start_backup_show',
      {
        args: {
          target: 'prod-eu',
          source: { kind: 'cluster' },
          snapshot: null,
        },
        creds: null,
      },
    ],
    opStartBackupEnablePrepare: [
      () =>
        api.opStartBackupEnablePrepare({
          target: 'prod-eu',
          bucket: 'my-bucket',
          endpoint: 'nbg1.your-objectstorage.com',
          prefix: null,
          credentialName: null,
          clusterName: null,
          at: '03:00',
          check: '06:00',
          timezone: 'UTC',
          keepDaily: 7,
          keepWeekly: 4,
          keepMonthly: 6,
          enforce: null,
          stagingMode: null,
          failureWebhook: null,
          iHaveSavedCredentials: true,
          runInitialBackup: false,
        }),
      'op_start_backup_enable_prepare',
      {
        args: {
          target: 'prod-eu',
          bucket: 'my-bucket',
          endpoint: 'nbg1.your-objectstorage.com',
          prefix: null,
          credentialName: null,
          clusterName: null,
          at: '03:00',
          check: '06:00',
          timezone: 'UTC',
          keepDaily: 7,
          keepWeekly: 4,
          keepMonthly: 6,
          enforce: null,
          stagingMode: null,
          failureWebhook: null,
          iHaveSavedCredentials: true,
          runInitialBackup: false,
        },
        creds: null,
      },
    ],
    opStartBackupDisablePrepare: [
      () => api.opStartBackupDisablePrepare({ target: 'prod-eu' }),
      'op_start_backup_disable_prepare',
      { args: { target: 'prod-eu' } },
    ],
    opStartBackupSetPrepare: [
      () => api.opStartBackupSetPrepare({ target: 'prod-eu', key: 'keep-daily', value: '14' }),
      'op_start_backup_set_prepare',
      { args: { target: 'prod-eu', key: 'keep-daily', value: '14' } },
    ],
    opStartBackupRunPrepare: [
      () => api.opStartBackupRunPrepare({ target: 'prod-eu', wait: false, timeoutMinutes: null }),
      'op_start_backup_run_prepare',
      { args: { target: 'prod-eu', wait: false, timeoutMinutes: null } },
    ],
    opStartBackupCreatePrepare: [
      () =>
        api.opStartBackupCreatePrepare({
          target: 'prod-eu',
          namespaces: [],
          select: false,
          repo: null,
          stagingMode: 'sequential',
        }),
      'op_start_backup_create_prepare',
      {
        args: {
          target: 'prod-eu',
          namespaces: [],
          select: false,
          repo: null,
          stagingMode: 'sequential',
        },
        creds: null,
      },
    ],
    opStartBackupExportPrepare: [
      () =>
        api.opStartBackupExportPrepare({
          target: 'prod-eu',
          namespaces: [],
          select: false,
          outDir: null,
        }),
      'op_start_backup_export_prepare',
      {
        args: {
          target: 'prod-eu',
          namespaces: [],
          select: false,
          outDir: null,
        },
      },
    ],
    opStartBackupCheckPrepare: [
      () =>
        api.opStartBackupCheckPrepare({
          target: 'prod-eu',
          source: { kind: 'cluster' },
          readData: false,
        }),
      'op_start_backup_check_prepare',
      {
        args: {
          target: 'prod-eu',
          source: { kind: 'cluster' },
          readData: false,
        },
        creds: null,
      },
    ],
    opStartBackupUnlockPrepare: [
      () =>
        api.opStartBackupUnlockPrepare({
          target: 'prod-eu',
          source: { kind: 'cluster' },
        }),
      'op_start_backup_unlock_prepare',
      {
        args: {
          target: 'prod-eu',
          source: { kind: 'cluster' },
        },
        creds: null,
      },
    ],
    opStartBackupPrunePrepare: [
      () =>
        api.opStartBackupPrunePrepare({
          target: 'prod-eu',
          source: { kind: 'cluster' },
          keepDaily: 7,
          keepWeekly: 4,
          keepMonthly: 6,
          timezone: 'UTC',
          clusterUidOverride: null,
        }),
      'op_start_backup_prune_prepare',
      {
        args: {
          target: 'prod-eu',
          source: { kind: 'cluster' },
          keepDaily: 7,
          keepWeekly: 4,
          keepMonthly: 6,
          timezone: 'UTC',
          clusterUidOverride: null,
        },
        creds: null,
      },
    ],
    opStartBackupRestorePrepare: [
      () =>
        api.opStartBackupRestorePrepare({
          target: 'prod-eu',
          source: { kind: 'cluster' },
          snapshot: null,
          dataOnly: true,
          reprovision: false,
          schedulePolicy: null,
        }),
      'op_start_backup_restore_prepare',
      {
        args: {
          target: 'prod-eu',
          source: { kind: 'cluster' },
          snapshot: null,
          dataOnly: true,
          reprovision: false,
          schedulePolicy: null,
        },
        creds: null,
      },
    ],
    addScaffoldSuggest: [
      () => api.addScaffoldSuggest('/picked/landing', 307),
      'add_scaffold_suggest',
      { folder: '/picked/landing', readId: 307 },
    ],
    addScaffoldPrepare: [
      () =>
        api.addScaffoldPrepare(
          {
            folder: '/picked/landing',
            runtimeSlug: 'bun',
            name: 'demo',
            namespace: 'demo-ns',
            needs: ['pg'],
          },
          308,
        ),
      'add_scaffold_prepare',
      {
        args: {
          folder: '/picked/landing',
          runtimeSlug: 'bun',
          name: 'demo',
          namespace: 'demo-ns',
          needs: ['pg'],
        },
        readId: 308,
      },
    ],
    scaffoldPrepare: [
      () =>
        api.scaffoldPrepare(
          {
            folder: '/picked/landing',
            intent: 'create',
            runtimeSlug: 'bun',
            name: 'demo',
            namespace: 'demo-ns',
            needs: ['pg'],
          },
          314,
        ),
      'scaffold_prepare',
      {
        args: {
          folder: '/picked/landing',
          intent: 'create',
          runtimeSlug: 'bun',
          name: 'demo',
          namespace: 'demo-ns',
          needs: ['pg'],
        },
        readId: 314,
      },
    ],
    notifierInfo: [() => api.notifierInfo(), 'notifier_info', {}],
    notifierSetTarget: [
      () => api.notifierSetTarget('prod-eu', false),
      'notifier_set_target',
      { target: 'prod-eu', enabled: false },
    ],
    inboxList: [() => api.inboxList(), 'inbox_list', {}],
    inboxMark: [
      () => api.inboxMark(['entry-1'], true),
      'inbox_mark',
      { ids: ['entry-1'], read: true },
    ],
    inboxMarkAllRead: [() => api.inboxMarkAllRead(), 'inbox_mark_all_read', {}],
    trayInfo: [() => api.trayInfo(), 'tray_info', {}],
    trayNoticeReply: [
      () => api.trayNoticeReply(7, 'continue'),
      'tray_notice_reply',
      { requestId: 7, choice: 'continue' },
    ],
    trayNoticePrepare: [() => api.trayNoticePrepare(), 'tray_notice_prepare', {}],
    trayNoticeReady: [() => api.trayNoticeReady(7), 'tray_notice_ready', { registration: 7 }],
    trayNoticeRevoke: [() => api.trayNoticeRevoke(7), 'tray_notice_revoke', { registration: 7 }],
    noticePermissionRead: [() => api.noticePermissionRead(), 'notice_permission_read', {}],
    noticePermissionRequest: [() => api.noticePermissionRequest(), 'notice_permission_request', {}],
    noticePermissionIntroductionTake: [
      () => api.noticePermissionIntroductionTake(),
      'notice_permission_introduction_take',
      {},
    ],
    targetAccessStatus: [
      () => api.targetAccessStatus({ target: 'prod-eu' }),
      'target_access_status',
      { args: { target: 'prod-eu' } },
    ],
    opStartLifecycleUpPrepare: [
      () => api.opStartLifecycleUpPrepare({ target: 'prod-eu', serverType: null }),
      'op_start_lifecycle_up_prepare',
      { args: { target: 'prod-eu', serverType: null } },
    ],
    opStartLifecycleApplyPrepare: [
      () => api.opStartLifecycleApplyPrepare({ target: 'prod-eu', serverType: 'cpx22' }),
      'op_start_lifecycle_apply_prepare',
      { args: { target: 'prod-eu', serverType: 'cpx22' } },
    ],
    opStartLifecycleDestroyPrepare: [
      () => api.opStartLifecycleDestroyPrepare({ target: 'prod-eu' }),
      'op_start_lifecycle_destroy_prepare',
      { args: { target: 'prod-eu' } },
    ],
    opStartLifecycleImportPrepare: [
      () => api.opStartLifecycleImportPrepare({ target: 'prod-eu', force: false }),
      'op_start_lifecycle_import_prepare',
      { args: { target: 'prod-eu', force: false } },
    ],
    opStartLifecycleBootstrapPrepare: [
      () =>
        api.opStartLifecycleBootstrapPrepare({
          target: 'prod-eu',
          skipCilium: null,
          ciliumIpv4Only: null,
          platformVersion: null,
        }),
      'op_start_lifecycle_bootstrap_prepare',
      {
        args: {
          target: 'prod-eu',
          skipCilium: null,
          ciliumIpv4Only: null,
          platformVersion: null,
        },
      },
    ],
    opStartLifecycleKubeconfig: [
      () =>
        api.opStartLifecycleKubeconfig({
          target: 'prod-eu',
          refresh: false,
          replaceLostKey: false,
        }),
      'op_start_lifecycle_kubeconfig',
      { args: { target: 'prod-eu', refresh: false, replaceLostKey: false } },
    ],
    opStartLifecycleArgocdCreds: [
      () => api.opStartLifecycleArgocdCreds({ target: 'prod-eu', refresh: false }),
      'op_start_lifecycle_argocd_creds',
      { args: { target: 'prod-eu', refresh: false } },
    ],
    opStartLifecycleOpenArgocd: [
      () =>
        api.opStartLifecycleOpenArgocd({
          target: 'prod-eu',
          allProjects: false,
          project: null,
          localPort: null,
          openBrowser: false,
          copyCredentials: null,
        }),
      'op_start_lifecycle_open_argocd',
      {
        args: {
          target: 'prod-eu',
          allProjects: false,
          project: null,
          localPort: null,
          openBrowser: false,
          copyCredentials: null,
        },
      },
    ],
    opStartNodePrepPrepare: [
      () => api.opStartNodePrepPrepare({ target: 'prod-eu' }),
      'op_start_node_prep_prepare',
      { args: { target: 'prod-eu' } },
    ],
    clearSecretClipboard: [() => api.clearSecretClipboard(), 'clear_secret_clipboard', {}],
    updateCheck: [() => api.updateCheck(), 'update_check', {}],
    updateInstall: [
      () => api.updateInstall({ expectedVersion: '0.1.1', relaunch: true }),
      'update_install',
      { args: { expectedVersion: '0.1.1', relaunch: true } },
    ],
  });

  test('every exported function is covered, and together they call every command', async () => {
    const table = cases(new Channel<OpEvent>());
    const functions = Object.entries(api)
      // Every function but the error helpers calls a command.
      .filter(
        ([, value]) =>
          typeof value === 'function' &&
          value !== api.IpcError &&
          value !== api.uiErrorOf &&
          value !== api.onAuthRefusal,
      )
      .map(([name]) => name);
    expect(functions.sort()).toEqual(Object.keys(table).sort());
    for (const [run] of Object.values(table)) await run();
    expect(new Set(calls.map((c) => c.cmd))).toEqual(new Set(api.API_COMMANDS));
  });

  test('with the arguments Rust reads', async () => {
    for (const [name, [run, cmd, args]] of Object.entries(cases(new Channel<OpEvent>()))) {
      calls = [];
      await run();
      expect(calls, name).toEqual([{ cmd, args }]);
    }
  });

  test("op_execute sends the confirm dialog's password only when there is one", async () => {
    const channel = new Channel<OpEvent>();
    await api.opExecute(7, channel, 'open sesame');
    await api.opExecute(7, channel);
    expect(calls.map((c) => c.args)).toEqual([
      { opId: 7, onEvent: channel, password: 'open sesame' },
      { opId: 7, onEvent: channel },
    ]);
    expect(Object.keys(calls[1]?.args as object)).not.toContain('password');
  });
});

test('an answer passes through', async () => {
  answer = (cmd) => (cmd === 'settings_get' ? SETTINGS : null);
  expect(await api.settingsGet()).toEqual(SETTINGS);
});

describe('a rejection is an IpcError', () => {
  test('carrying the UiError the command answered with', async () => {
    const locked: UiError = {
      code: DESKTOP_ERROR_CODES.LOCKED,
      message: 'AppRafter is locked.',
      help: null,
      causes: [],
      fields: {},
    };
    answer = () => Promise.reject(locked);
    const error = await api.opList().catch((e: unknown) => e);
    expect(error).toBeInstanceOf(api.IpcError);
    expect(error).toMatchObject({
      command: 'op_list',
      error: locked,
      message: 'AppRafter is locked.',
    });
  });

  test("or Tauri's own refusal (a string), with no code", async () => {
    answer = () =>
      Promise.reject('op_cancel not allowed. Permissions associated with this command');
    const error = await api.opCancel(1).catch((e: unknown) => e);
    expect(error).toBeInstanceOf(api.IpcError);
    expect((error as api.IpcError).error).toEqual({
      code: null,
      message: 'op_cancel not allowed. Permissions associated with this command',
      help: null,
      causes: [],
      fields: {},
    });
  });
});

describe('onAuthRefusal', () => {
  const refusal = (code: string | null): UiError => ({
    code,
    message: 'refused',
    help: null,
    causes: [],
    fields: {},
  });

  test('hears every authentication refusal, from whichever command, before the caller does', async () => {
    const heard: (string | null)[] = [];
    const off = api.onAuthRefusal((error) => heard.push(error.code));
    try {
      const codes = [
        DESKTOP_ERROR_CODES.AUTH_UNAVAILABLE,
        DESKTOP_ERROR_CODES.AUTH_FAILED,
        DESKTOP_ERROR_CODES.AUTH_BUSY,
      ];
      const calls = [
        () => api.unlock(),
        () => api.unlockWithPassword('guess'),
        () => api.opExecute(7, new Channel<OpEvent>(), 'guess'),
      ];
      for (const [index, code] of codes.entries()) {
        answer = () => Promise.reject(refusal(code));
        const seen = await (calls[index] as () => Promise<unknown>)().catch(() => [...heard]);
        expect(seen).toEqual(codes.slice(0, index + 1));
      }
    } finally {
      off();
    }
  });

  test('not what says nothing about authentication: a cancel, the lock, a plain error', async () => {
    const heard: unknown[] = [];
    const off = api.onAuthRefusal((error) => heard.push(error));
    try {
      for (const code of [
        DESKTOP_ERROR_CODES.AUTH_CANCELLED,
        DESKTOP_ERROR_CODES.LOCKED,
        DESKTOP_ERROR_CODES.PLAN_NOT_FOUND,
        null,
      ]) {
        answer = () => Promise.reject(refusal(code));
        await api.unlock().catch(() => undefined);
      }
      expect(heard).toEqual([]);
    } finally {
      off();
    }
  });

  test('a listener that throws is reported and the caller still gets the refusal', async () => {
    const errors: unknown[] = [];
    const original = console.error;
    console.error = (...args: unknown[]) => errors.push(args);
    const off = api.onAuthRefusal(() => {
      throw new Error('listener bug');
    });
    try {
      answer = () => Promise.reject(refusal(DESKTOP_ERROR_CODES.AUTH_FAILED));
      const error = await api.unlock().catch((e: unknown) => e);
      expect((error as api.IpcError).error.code).toBe(DESKTOP_ERROR_CODES.AUTH_FAILED);
      expect(errors).toHaveLength(1);
    } finally {
      off();
      console.error = original;
    }
  });

  test('once its unsubscribe is called, a listener hears nothing more', async () => {
    const heard: unknown[] = [];
    api.onAuthRefusal((error) => heard.push(error))();
    answer = () => Promise.reject(refusal(DESKTOP_ERROR_CODES.AUTH_FAILED));
    await api.unlock().catch(() => undefined);
    expect(heard).toEqual([]);
  });
});

test('uiErrorOf reads an IpcError, a UiError, an Error or anything else as a UiError', () => {
  const locked: UiError = {
    code: DESKTOP_ERROR_CODES.LOCKED,
    message: 'AppRafter is locked.',
    help: null,
    causes: [],
    fields: {},
  };
  const bare = (message: string): UiError => ({
    code: null,
    message,
    help: null,
    causes: [],
    fields: {},
  });
  expect(api.uiErrorOf(new api.IpcError('unlock', locked))).toBe(locked);
  expect(api.uiErrorOf(locked)).toBe(locked);
  expect(api.uiErrorOf(new Error('boom'))).toEqual(bare('boom'));
  expect(api.uiErrorOf('refused')).toEqual(bare('refused'));
});

test('optional doctor noPing and data namespace parameters serialize only when provided', async () => {
  await api.opStartDoctor('prod-eu', true);
  await api.dataDbList('prod-eu', 11, 'shop');
  await api.dataDbList('prod-eu', 12, '   ');
  await api.dataVolumeList('prod-eu', 13, 'media');
  expect(calls).toEqual([
    { cmd: 'op_start_doctor', args: { target: 'prod-eu', noPing: true } },
    { cmd: 'data_db_list', args: { target: 'prod-eu', readId: 11, namespace: 'shop' } },
    { cmd: 'data_db_list', args: { target: 'prod-eu', readId: 12 } },
    { cmd: 'data_volume_list', args: { target: 'prod-eu', readId: 13, namespace: 'media' } },
  ]);
});
