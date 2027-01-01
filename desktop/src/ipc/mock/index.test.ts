// SPDX-License-Identifier: FSL-1.1-Apache-2.0
import { afterEach, describe, expect, jest, test } from 'bun:test';
import { Channel } from '@tauri-apps/api/core';
import { clearMocks } from '@tauri-apps/api/mocks';
import { settleIpc } from '../../test/settle';
import * as api from '../api';
import { IpcError } from '../api';
import { onLockChanged, onTrayChanged, onWindowVisibility } from '../events';
import { ALLOWED_WHILE_LOCKED, type COMMANDS } from '../generated/commands';
import { DESKTOP_ERROR_CODES } from '../generated/errors';
import type { LockState } from '../generated/LockState';
import type { OpEvent } from '../generated/OpEvent';
import type { ToolId } from '../generated/ToolId';
import { HETZNER_TOKEN_LEN } from '../generated/target';
import type { WindowVisibility } from '../generated/WindowVisibility';
import {
  installMockIpc,
  MOCK_BACKOFF,
  MOCK_PAM_SAYS,
  MOCK_PASSWORD,
  type MockD5Harness,
  mockOptionsFromUrl,
  mockTray,
} from './index';

afterEach(async () => {
  await settleIpc();
  clearMocks();
});

const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

/** Every command, called the way the app calls it. */
function callEach(): Record<(typeof COMMANDS)[number], () => Promise<unknown>> {
  const channel = new Channel<OpEvent>();
  return {
    activity: () => api.activity(),
    app_info: () => api.appInfo(),
    lock_now: () => api.lockNow(),
    lock_status: () => api.lockStatus(),
    op_cancel: () => api.opCancel(1),
    op_discard: () => api.opDiscard(1),
    op_execute: () => api.opExecute(1, channel),
    op_list: () => api.opList(),
    op_subscribe: () => api.opSubscribe(1, channel),
    op_unsubscribe: () => api.opUnsubscribe(1, 1),
    quit: () => api.quit(),
    settings_get: () => api.settingsGet(),
    settings_set: async () => api.settingsSet(await api.settingsGet()),
    unlock: () => api.unlock(),
    unlock_with_password: () => api.unlockWithPassword(MOCK_PASSWORD),
    window_ready: () => api.windowReady(),
    theme_apply: () => api.themeApply('system'),
    target_list: () => api.targetList(),
    target_show: () => api.targetShow('prod-eu'),
    ssh_key_candidates: () => api.sshKeyCandidates(),
    ssh_key_inspect: () => api.sshKeyInspect('~/.ssh/id_ed25519.pub'),
    toolchain_status: () => api.toolchainStatus(),
    whoami: () => api.whoami(),
    op_start_verify_token: () =>
      api.opStartVerifyToken('hetzner-cloud', 'k'.repeat(HETZNER_TOKEN_LEN)),
    op_start_machine_catalogue: () =>
      api.opStartMachineCatalogue({ kind: 'target', name: 'prod-eu' }),
    op_start_region_latencies: () => api.opStartRegionLatencies(['nbg1', 'hel1']),
    op_start_doctor: () => api.opStartDoctor('prod-eu'),
    op_start_whoami: () => api.opStartWhoami(),
    op_plan_target_add: () =>
      api.opPlanTargetAdd({
        name: 'lab-2',
        provider: 'hetzner-cloud',
        draftId: 3,
        sshKey: null,
        region: 'nbg1',
        tier: 'solo',
        serverType: 'cx22',
        clusterName: null,
      }),
    op_plan_target_renew: () =>
      api.opPlanTargetRenew('prod-eu', 'k'.repeat(HETZNER_TOKEN_LEN), null),
    op_plan_target_use: () => api.opPlanTargetUse('prod-eu'),
    op_plan_target_rename: () => api.opPlanTargetRename('prod-eu', 'prod-us'),
    op_plan_target_remove: () => api.opPlanTargetRemove('prod-eu'),
    op_plan_target_machine: () => api.opPlanTargetMachine('lab', 'cx32', null),
    target_draft_discard: () => api.targetDraftDiscard(3),
    lock_info: () => api.lockInfo(),
    lock_on_ways: () => api.lockOnWays(),
    op_plan_lock_on: () => api.opPlanLockOn('lock_password', 'a lock password', null),
    op_confirm_recovery_key: () => api.opConfirmRecoveryKey(1, 'typed'),
    copy_recovery_key: () => api.copyRecoveryKey(1),
    op_recovery_key_saved: () => api.opRecoveryKeySaved(1),
    op_plan_lock_finish: () => api.opPlanLockFinish('a lock password', 'a key'),
    op_plan_lock_off: () => api.opPlanLockOff(),
    op_plan_slot_remove: () => api.opPlanSlotRemove('password'),
    op_plan_slot_add: () => api.opPlanSlotAdd('password'),
    op_slot_material: () => api.opSlotMaterial(1, 'secret'),
    op_plan_rekey: () => api.opPlanRekey(),
    op_plan_recovery: () => api.opPlanRecovery(),
    op_key_change_open: () => api.opKeyChangeOpen(1, 'secret'),
    op_key_change_answer: () => api.opKeyChangeAnswer(1, 'answer'),
    cluster_status: () => api.clusterStatus('prod-eu', 301),
    cluster_top: () => api.clusterTop('prod-eu', 302),
    platform_show: () => api.platformShow('prod-eu', 303),
    app_list: () => api.appList('prod-eu', undefined, undefined, undefined, 304),
    app_status: () =>
      api.appStatus('prod-eu', 'web-prod', null, undefined, undefined, undefined, 305),
    migration_plans: () => api.migrationPlans('prod-eu', 316),
    migration_plan: () => api.migrationPlan('prod-eu', 'shop', 'shop-1', 317),
    data_db_list: () => api.dataDbList('prod-eu', 318),
    data_db_status: () => api.dataDbStatus('prod-eu', 'shop', 'orders-db', 319),
    data_volume_list: () => api.dataVolumeList('prod-eu', 320),
    data_volume_status: () => api.dataVolumeStatus('prod-eu', 'media', 'uploads', 321),
    data_secret_list: () => api.dataSecretList('prod-eu', 322),
    data_repo_creds_list: () => api.dataRepoCredsList('prod-eu', 323),
    data_repo_creds_show: () => api.dataRepoCredsShow('prod-eu', 'gh-acme', 324),
    network_ip: () => api.networkIp('prod-eu', 325),
    network_domains_list: () => api.networkDomainsList('prod-eu', 326),
    network_egress_show: () => api.networkEgressShow('prod-eu', 327),
    backup_status: () => api.backupStatus('prod-eu', 328),
    add_source_inspect: () => api.addSourceInspect('/picked/landing', 'origin', 306),
    app_add_hints: () => api.appAddHints('prod-eu', 312),
    app_validate: () => api.appValidate('/picked/landing', 313),
    read_cancel: () => api.readCancel(7),
    op_start_node_status: () => api.opStartNodeStatus('prod-eu'),
    op_start_app_logs: () =>
      api.opStartAppLogs({
        target: 'prod-eu',
        registration: 'web-prod',
        workload: null,
        pod: null,
        follow: false,
        tail: -1,
        container: null,
      }),
    op_start_app_open: () =>
      api.opStartAppOpen({
        target: 'prod-eu',
        registration: 'web-prod',
        workload: 'web',
        containerPort: null,
        localPort: null,
        ack: null,
        openBrowser: false,
      }),
    op_start_app_add_prepare: () =>
      api.opStartAppAddPrepare({
        target: 'prod-eu',
        repoUrl: 'https://git.example.com/org/web',
        revision: 'main',
        directory: 'apps/web',
        logicalName: 'web',
        project: 'apps',
        namespace: 'web-prod-ns',
        env: null,
        gate: 'present',
        skipGitCheck: false,
      }),
    op_start_app_remove_prepare: () =>
      api.opStartAppRemovePrepare({
        target: 'prod-eu',
        registration: 'web-prod',
        scope: 'this_registration',
        keepData: false,
      }),
    op_start_app_restart_prepare: () =>
      api.opStartAppRestartPrepare({
        target: 'prod-eu',
        registration: 'web-prod',
        scope: { scope: 'every' },
      }),
    op_start_app_rotate_credentials_prepare: () =>
      api.opStartAppRotateCredentialsPrepare({
        target: 'prod-eu',
        registration: 'web-prod',
        claim: null,
      }),
    op_start_app_rollback_prepare: () =>
      api.opStartAppRollbackPrepare({
        target: 'prod-eu',
        registration: 'web-prod',
        scope: { scope: 'registration' },
        destination: { to: 'previous' },
      }),
    op_start_app_unpin_prepare: () =>
      api.opStartAppUnpinPrepare({
        target: 'prod-eu',
        registration: 'api-prod',
        workload: 'api',
      }),
    op_start_migration_approve_prepare: () =>
      api.opStartMigrationApprovePrepare({
        target: 'prod-eu',
        namespace: 'shop',
        name: 'shop-1',
      }),
    op_start_migration_reject_prepare: () =>
      api.opStartMigrationRejectPrepare({
        target: 'prod-eu',
        namespace: 'apprafter-system',
        name: 'platform-pending',
      }),
    op_start_db_create_prepare: () =>
      api.opStartDbCreatePrepare({
        target: 'prod-eu',
        name: 'cache',
        namespace: 'shop',
        dbType: 'redis',
        size: 'small',
        extensions: [],
        persistent: false,
      }),
    op_start_db_remove_prepare: () =>
      api.opStartDbRemovePrepare({
        target: 'prod-eu',
        namespace: 'shop',
        name: 'session-cache',
      }),
    op_start_volume_create_prepare: () =>
      api.opStartVolumeCreatePrepare({
        target: 'prod-eu',
        name: 'scratch',
        namespace: 'media',
        size: '5Gi',
      }),
    op_start_volume_remove_prepare: () =>
      api.opStartVolumeRemovePrepare({
        target: 'prod-eu',
        namespace: 'media',
        name: 'exports',
      }),
    op_start_secret_seal_prepare: () =>
      api.opStartSecretSealPrepare({
        target: 'prod-eu',
        namespace: 'shop',
        name: 'worker-env',
        entries: [{ key: 'QUEUE_TOKEN', value: 'token-value' }],
        createNamespace: false,
      }),
    op_start_secret_remove_prepare: () =>
      api.opStartSecretRemovePrepare({
        target: 'prod-eu',
        namespace: 'shop',
        name: 'worker-env',
      }),
    op_start_repo_creds_add_prepare: () =>
      api.opStartRepoCredsAddPrepare(
        {
          target: 'prod-eu',
          name: 'gh-added',
          urlPrefix: 'https://github.com/acme',
          authType: 'pat',
          username: 'git',
          skipValidation: false,
        },
        `ghp_${'a'.repeat(36)}`,
      ),
    op_start_repo_creds_rotate_prepare: () =>
      api.opStartRepoCredsRotatePrepare(
        {
          target: 'prod-eu',
          name: 'gh-acme',
          skipValidation: false,
        },
        `ghp_${'b'.repeat(36)}`,
      ),
    op_start_repo_creds_remove_prepare: () =>
      api.opStartRepoCredsRemovePrepare({
        target: 'prod-eu',
        name: 'gitlab-tools',
        force: false,
      }),
    op_start_domain_add_prepare: () =>
      api.opStartDomainAddPrepare({
        target: 'prod-eu',
        domain: 'stage.example.com',
        cert: 'origin-tls',
        addedBy: null,
      }),
    op_start_domain_remove_prepare: () =>
      api.opStartDomainRemovePrepare({
        target: 'prod-eu',
        domain: 'apps.example.com',
        force: false,
      }),
    op_start_cert_import_prepare: () =>
      api.opStartCertImportPrepare(
        {
          target: 'prod-eu',
          name: 'cf-new',
          namespace: 'apprafter-system',
          replace: false,
        },
        '-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----',
        '-----BEGIN PRIVATE KEY-----\nBBBB\n-----END PRIVATE KEY-----',
      ),
    op_start_firewall_toggle_prepare: () =>
      api.opStartFirewallTogglePrepare({
        target: 'prod-eu',
        enable: true,
      }),
    op_start_egress_set_prepare: () =>
      api.opStartEgressSetPrepare({
        target: 'prod-eu',
        profile: 'strict',
      }),
    op_start_platform_recheck: () => api.opStartPlatformRecheck({ target: 'prod-eu' }),
    op_start_platform_upgrade_prepare: () =>
      api.opStartPlatformUpgradePrepare({ target: 'prod-eu', to: null, cached: false }),
    op_start_platform_freeze_prepare: () =>
      api.opStartPlatformFreezePrepare({
        target: 'prod-eu',
        component: 'cilium',
        version: null,
      }),
    op_start_platform_unfreeze_prepare: () =>
      api.opStartPlatformUnfreezePrepare({ target: 'prod-eu', component: 'cilium' }),
    op_start_platform_rescue_prepare: () => api.opStartPlatformRescuePrepare({ target: 'prod-eu' }),
    op_start_platform_autoscale_set_prepare: () =>
      api.opStartPlatformAutoscaleSetPrepare({ target: 'prod-eu', mode: 'up-only' }),
    op_start_platform_env_set_prepare: () =>
      api.opStartPlatformEnvSetPrepare({ target: 'prod-eu', env: 'staging' }),
    op_start_backup_list: () =>
      api.opStartBackupList({
        target: 'prod-eu',
        source: { kind: 'cluster' },
        details: false,
        allClusters: false,
      }),
    op_start_backup_show: () =>
      api.opStartBackupShow({
        target: 'prod-eu',
        source: { kind: 'cluster' },
        snapshot: null,
      }),
    op_start_backup_enable_prepare: () =>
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
    op_start_backup_disable_prepare: () => api.opStartBackupDisablePrepare({ target: 'prod-eu' }),
    op_start_backup_set_prepare: () =>
      api.opStartBackupSetPrepare({ target: 'prod-eu', key: 'keep-daily', value: '14' }),
    op_start_backup_run_prepare: () =>
      api.opStartBackupRunPrepare({ target: 'prod-eu', wait: false, timeoutMinutes: null }),
    op_start_backup_create_prepare: () =>
      api.opStartBackupCreatePrepare({
        target: 'prod-eu',
        namespaces: [],
        select: false,
        repo: null,
        stagingMode: 'sequential',
      }),
    op_start_backup_export_prepare: () =>
      api.opStartBackupExportPrepare({
        target: 'prod-eu',
        namespaces: [],
        select: false,
        outDir: null,
      }),
    op_start_backup_check_prepare: () =>
      api.opStartBackupCheckPrepare({
        target: 'prod-eu',
        source: { kind: 'cluster' },
        readData: false,
      }),
    op_start_backup_unlock_prepare: () =>
      api.opStartBackupUnlockPrepare({
        target: 'prod-eu',
        source: { kind: 'cluster' },
      }),
    op_start_backup_prune_prepare: () =>
      api.opStartBackupPrunePrepare({
        target: 'prod-eu',
        source: { kind: 'cluster' },
        keepDaily: 7,
        keepWeekly: 4,
        keepMonthly: 6,
        timezone: 'UTC',
        clusterUidOverride: null,
      }),
    op_start_backup_restore_prepare: () =>
      api.opStartBackupRestorePrepare({
        target: 'prod-eu',
        source: { kind: 'cluster' },
        snapshot: null,
        dataOnly: true,
        reprovision: false,
        schedulePolicy: null,
      }),
    target_access_status: () => api.targetAccessStatus({ target: 'prod-eu' }),
    op_start_lifecycle_up_prepare: () =>
      api.opStartLifecycleUpPrepare({ target: 'prod-eu', serverType: null }),
    op_start_lifecycle_apply_prepare: () =>
      api.opStartLifecycleApplyPrepare({ target: 'prod-eu', serverType: null }),
    op_start_lifecycle_destroy_prepare: () =>
      api.opStartLifecycleDestroyPrepare({ target: 'prod-eu' }),
    op_start_lifecycle_import_prepare: () =>
      api.opStartLifecycleImportPrepare({ target: 'prod-eu', force: true }),
    op_start_lifecycle_bootstrap_prepare: () =>
      api.opStartLifecycleBootstrapPrepare({
        target: 'prod-eu',
        skipCilium: null,
        ciliumIpv4Only: null,
        platformVersion: null,
      }),
    op_start_lifecycle_kubeconfig: () =>
      api.opStartLifecycleKubeconfig({
        target: 'prod-eu',
        refresh: false,
        replaceLostKey: false,
      }),
    op_start_lifecycle_argocd_creds: () =>
      api.opStartLifecycleArgocdCreds({ target: 'prod-eu', refresh: false }),
    op_start_lifecycle_open_argocd: () =>
      api.opStartLifecycleOpenArgocd({
        target: 'prod-eu',
        allProjects: false,
        project: null,
        localPort: 9443,
        openBrowser: false,
        copyCredentials: false,
      }),
    op_start_node_prep_prepare: () => api.opStartNodePrepPrepare({ target: 'prod-eu' }),
    clear_secret_clipboard: () => api.clearSecretClipboard(),
    add_scaffold_suggest: () => api.addScaffoldSuggest('/picked/landing', 307),
    add_scaffold_prepare: () =>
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
    scaffold_prepare: () =>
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
    notifier_info: () => api.notifierInfo(),
    notifier_set_target: () => api.notifierSetTarget('prod-eu', false),
    inbox_list: () => api.inboxList(),
    inbox_mark: () => api.inboxMark(['d5-inbox-1'], true),
    inbox_mark_all_read: () => api.inboxMarkAllRead(),
    tray_info: () => api.trayInfo(),
    tray_notice_reply: () => api.trayNoticeReply(1, 'continue'),
    tray_notice_prepare: () => api.trayNoticePrepare(),
    tray_notice_ready: () => api.trayNoticeReady(1),
    tray_notice_revoke: () => api.trayNoticeRevoke(1),
    notice_permission_read: () => api.noticePermissionRead(),
    notice_permission_request: () => api.noticePermissionRequest(),
    notice_permission_introduction_take: () => api.noticePermissionIntroductionTake(),
    update_check: () => api.updateCheck(),
    update_install: () => api.updateInstall({ expectedVersion: '0.1.1', relaunch: false }),
  };
}

/** The UiError code a call rejected with, or 'answered'. */
async function outcome(call: () => Promise<unknown>): Promise<string | null> {
  try {
    await call();
    return 'answered';
  } catch (e) {
    if (!(e instanceof IpcError)) throw e;
    return e.error.code;
  }
}

describe('installMockIpc', () => {
  test('starts locked at startup, and answers only what Rust answers while locked', async () => {
    installMockIpc();
    const state = await api.lockStatus();
    expect(state).toMatchObject({ locked: true, reason: 'startup', autoLockMinutes: 10 });
    for (const [name, call] of Object.entries(callEach())) {
      if (name === 'unlock' || name === 'unlock_with_password') continue;
      const allowed = (ALLOWED_WHILE_LOCKED as readonly string[]).includes(name);
      const code = await outcome(call);
      if (allowed) expect(code, name).not.toBe(DESKTOP_ERROR_CODES.LOCKED);
      else expect(code, name).toBe(DESKTOP_ERROR_CODES.LOCKED);
    }
  });

  test('the tray answers locked: the cache is truthful and a reply without a native flow is the codeless refusal', async () => {
    installMockIpc();
    // Still locked at startup: both tray commands are answered while locked,
    // as Rust answers them with no flow active.
    expect((await api.lockStatus()).locked).toBe(true);
    expect(await api.trayInfo()).toEqual({
      capability: { status: 'unknown', reason: null },
      closeNotice: null,
    });
    const refusal = {
      code: null,
      message: 'the close notice flow is not active; the request was left unchanged',
      help: null,
      causes: [],
      fields: {},
    };
    for (const choice of ['continue', 'cancel'] as const) {
      const error = await api.trayNoticeReply(1, choice).catch((e: unknown) => e);
      expect(error).toBeInstanceOf(api.IpcError);
      expect((error as api.IpcError).error).toEqual(refusal);
    }
  });

  test('the tray harness drives the native side: set reads back over tray-changed, and replies behave as told', async () => {
    installMockIpc();
    const hints: number[] = [];
    const unlisten = await onTrayChanged(() => hints.push(hints.length + 1));
    // The fresh install refuses, word for word; `behave` can restore exactly that.
    await expect(api.trayNoticeReply(4, 'continue')).rejects.toMatchObject({
      error: {
        code: null,
        message: 'the close notice flow is not active; the request was left unchanged',
      },
    });
    mockTray().behave({
      error: {
        code: 'apprafter::tray::io',
        message: 'the tray write failed',
        help: null,
        causes: [],
        fields: {},
      },
    });
    const failed = await api.trayNoticeReply(4, 'continue').catch((e: unknown) => e);
    expect((failed as api.IpcError).error.message).toBe('the tray write failed');
    mockTray().behave('hold');
    let settled = false;
    const held = api.trayNoticeReply(4, 'cancel').then(() => {
      settled = true;
    });
    await settle();
    expect(settled).toBe(false);
    mockTray().answerHeld('ok');
    await held;
    expect(settled).toBe(true);
    // The trace names what the page asked, in order, request ids as they were sent.
    expect(mockTray().trace()).toEqual([
      { requestId: 4, choice: 'continue' },
      { requestId: 4, choice: 'continue' },
      { requestId: 4, choice: 'cancel' },
    ]);
    // `set` is the native cache, announced by the payloadless hint on the real event wire.
    await mockTray().set({
      capability: { status: 'available' },
      closeNotice: { requestId: 7 },
    });
    expect(await api.trayInfo()).toEqual({
      capability: { status: 'available' },
      closeNotice: { requestId: 7 },
    });
    await settle();
    expect(hints).toEqual([1]);
    unlisten();
  });

  test('the readiness lifecycle is native-faithful: one current registration, stale ids refused, revoke hints, replacements replace', async () => {
    installMockIpc();
    // Answered while locked, as Rust answers the handshake (the TrayHost
    // lives outside the lock gate).
    expect((await api.lockStatus()).locked).toBe(true);
    const first = await api.trayNoticePrepare();
    expect(first).toBe(1);
    expect(mockTray().readinessTrace()).toEqual([{ id: 1, event: 'prepare' }]);
    await api.trayNoticeReady(first);
    expect(mockTray().readinessTrace()).toEqual([
      { id: 1, event: 'prepare' },
      { id: 1, event: 'ready' },
    ]);
    // A foreign and a zero id: refused without mutating the episode.
    const refusal = {
      code: null,
      message: 'the readiness announcement was not accepted',
      help: null,
      causes: [],
      fields: {},
    };
    for (const stale of [0, 999]) {
      const error = await api.trayNoticeReady(stale).catch((e: unknown) => e);
      expect((error as api.IpcError).error).toEqual(refusal);
    }
    // A stale revoke is a truthful no-op that touches nothing.
    await api.trayNoticeRevoke(999);
    expect(mockTray().readinessTrace()).toHaveLength(2);
    // A replacement mints the next never-reused id; the old id goes stale.
    const second = await api.trayNoticePrepare();
    expect(second).toBe(2);
    await expect(api.trayNoticeReady(first)).rejects.toMatchObject({ error: refusal });
    await api.trayNoticeRevoke(first);
    expect(mockTray().readinessTrace()).toHaveLength(3);
    expect(mockTray().readinessTrace().at(-1)).toEqual({ id: 2, event: 'prepare' });
    // Revoking the current id retires the episode and answers idempotently.
    await api.trayNoticeRevoke(second);
    expect(mockTray().readinessTrace().at(-1)).toEqual({ id: 2, event: 'revoke' });
    await api.trayNoticeRevoke(second);
    expect(mockTray().readinessTrace()).toHaveLength(4);
    // The next prepare mints a fresh id from the same never-reused counter.
    expect(await api.trayNoticePrepare()).toBe(3);
  });

  test('failReadiness injects exactly one native failure, and the next honest call answers', async () => {
    installMockIpc();
    const failure = {
      code: null,
      message: 'close-notice readiness is not available; try again',
      help: null,
      causes: [],
      fields: {},
    };
    const refusal = {
      code: null,
      message: 'the readiness announcement was not accepted',
      help: null,
      causes: [],
      fields: {},
    };
    mockTray().failReadiness('prepare', failure);
    const refused = await api.trayNoticePrepare().catch((e: unknown) => e);
    expect((refused as api.IpcError).error).toEqual(failure);
    expect(await api.trayNoticePrepare()).toBe(1);
    // An armed ready failure is consumed by the next HONEST ready of the
    // current id; a stale id's refusal consumes nothing — proven by the
    // armed failure still rejecting the real call afterwards, and the
    // trace never recording a ready for the stale id.
    mockTray().failReadiness('ready', failure);
    await expect(api.trayNoticeReady(1)).rejects.toMatchObject({ error: failure });
    await api.trayNoticeReady(1);
    mockTray().failReadiness('ready', failure);
    await expect(api.trayNoticeReady(999)).rejects.toMatchObject({ error: refusal });
    await expect(api.trayNoticeReady(1)).rejects.toMatchObject({ error: failure });
    await api.trayNoticeReady(1);
    expect(mockTray().readinessTrace()).toEqual([
      { id: 1, event: 'prepare' },
      { id: 1, event: 'ready' },
      { id: 1, event: 'ready' },
    ]);
  });

  test('retirePage bumps the generation: old ids never ready again, the trace retires, the hint rides the wire', async () => {
    installMockIpc();
    const hints: number[] = [];
    const unlisten = await onTrayChanged(() => hints.push(hints.length + 1));
    const first = await api.trayNoticePrepare();
    await api.trayNoticeReady(first);
    await mockTray().retirePage();
    expect(mockTray().readinessTrace().at(-1)).toEqual({ id: 1, event: 'retire' });
    expect(hints).toEqual([1]);
    const refusal = {
      code: null,
      message: 'the readiness announcement was not accepted',
      help: null,
      causes: [],
      fields: {},
    };
    await expect(api.trayNoticeReady(first)).rejects.toMatchObject({ error: refusal });
    // The fresh id comes from the same never-reused counter.
    const fresh = await api.trayNoticePrepare();
    expect(fresh).toBe(2);
    await api.trayNoticeReady(fresh);
    await settle();
    unlisten();
  });

  test('window_ready replays the shown window’s snapshot after the listener, as reveal publishes', async () => {
    installMockIpc();
    const heard: WindowVisibility[] = [];
    const unlisten = await onWindowVisibility((visibility) => heard.push(visibility));
    // The demo window is naturally shown and minimized stays the unsupported ask's null:
    // the replay is the fact the B81 gate waits for, so a page's reads ride it with no
    // harness poke — the native reveal's publish at its answer.
    await api.windowReady();
    expect(heard).toEqual([{ visible: true, minimized: null }]);
    unlisten();
  });

  test('a window the harness hid before window_ready replays hidden, never an invented show', async () => {
    installMockIpc();
    const harness = (window as unknown as { __mockD5?: MockD5Harness }).__mockD5;
    if (harness === undefined) throw new Error('the mock IPC harness is not installed');
    await harness.setWindowVisible(false);
    const heard: WindowVisibility[] = [];
    const unlisten = await onWindowVisibility((visibility) => heard.push(visibility));
    await api.windowReady();
    expect(heard).toEqual([{ visible: false, minimized: null }]);
    unlisten();
  });

  test('?window=hidden starts the replay at the native pre-reveal state; the show is a fact', async () => {
    installMockIpc(mockOptionsFromUrl('?window=hidden'));
    const harness = (window as unknown as { __mockD5?: MockD5Harness }).__mockD5;
    if (harness === undefined) throw new Error('the mock IPC harness is not installed');
    const heard: WindowVisibility[] = [];
    const unlisten = await onWindowVisibility((visibility) => heard.push(visibility));
    await api.windowReady();
    expect(heard).toEqual([{ visible: false, minimized: null }]);
    // The show's own emit rides the same wire; only the replays are this test's subject.
    await harness.setWindowVisible(true);
    heard.length = 0;
    await api.windowReady();
    expect(heard).toEqual([{ visible: true, minimized: null }]);
    unlisten();
  });

  test('unlocked, every command has an answer (an unknown operation or draft is not found)', async () => {
    installMockIpc();
    await api.unlock();
    for (const [name, call] of Object.entries(callEach())) {
      // It would lock the app for the calls after it; the lock-changed test covers it.
      if (name === 'lock_now') continue;
      // A call naming a draft no verify made is refused at the command, as Rust refuses it.
      const fine: (string | null)[] = [
        'answered',
        DESKTOP_ERROR_CODES.PLAN_NOT_FOUND,
        DESKTOP_ERROR_CODES.DRAFT_NOT_FOUND,
        // A Finish where nothing was interrupted: Rust's usage words, with no listed code.
        null,
      ];
      expect(fine, name).toContain(await outcome(call));
    }
  });

  test('unlock and lock now emit lock-changed with the new state', async () => {
    installMockIpc();
    const heard: LockState[] = [];
    const unlisten = await onLockChanged((state) => heard.push(state));
    expect((await api.lockStatus()).seq).toBe(0);
    const unlocked = await api.unlock();
    expect(unlocked).toMatchObject({ locked: false, reason: null, seq: 1 });
    const locked = await api.lockNow();
    expect(locked).toMatchObject({ locked: true, reason: 'manual', seq: 2 });
    await settle();
    expect(heard.map((s) => [s.locked, s.seq])).toEqual([
      [false, 1],
      [true, 2],
    ]);
    unlisten();
  });

  test('on the PAM route the field unlocks with the demo password and refuses others as PAM would', async () => {
    installMockIpc({ auth: 'pam' });
    expect((await api.appInfo()).auth).toMatchObject({ method: 'pam', passwordField: true });
    const heard: LockState[] = [];
    const unlisten = await onLockChanged((state) => heard.push(state));
    const refused = await api.unlockWithPassword('guess').catch((e: unknown) => e);
    expect(refused).toBeInstanceOf(IpcError);
    expect((refused as IpcError).error).toMatchObject({
      code: DESKTOP_ERROR_CODES.AUTH_FAILED,
      fields: { exhausted: false, messages: [MOCK_PAM_SAYS] },
    });
    expect((await api.lockStatus()).locked).toBe(true);
    expect(await api.unlockWithPassword(MOCK_PASSWORD)).toMatchObject({ locked: false, seq: 1 });
    // Unlocked, nothing is checked.
    expect(await api.unlockWithPassword('guess')).toMatchObject({ locked: false, seq: 1 });
    await settle();
    expect(heard.map((s) => s.locked)).toEqual([false]);
    unlisten();
  });

  test("on the PAM route too many wrong passwords start Rust's back-off, saying how long it holds", async () => {
    jest.useFakeTimers();
    try {
      installMockIpc({ auth: 'pam' });
      const refusal = async (password: string) => {
        const refused = await api.unlockWithPassword(password).catch((e: unknown) => e);
        expect(refused).toBeInstanceOf(IpcError);
        return (refused as IpcError).error;
      };
      for (let i = 1; i < MOCK_BACKOFF.failures; i += 1) {
        expect((await refusal('guess')).fields).toEqual({
          exhausted: false,
          messages: [MOCK_PAM_SAYS],
        });
      }
      // The failure that starts it says how long it lasts, with what PAM said.
      expect(await refusal('guess')).toMatchObject({
        code: DESKTOP_ERROR_CODES.AUTH_FAILED,
        fields: { exhausted: true, retryInMs: MOCK_BACKOFF.refusalMs, messages: [MOCK_PAM_SAYS] },
      });
      // While it holds, even the right password is turned away unchecked, with what is left.
      jest.advanceTimersByTime(10_000);
      expect((await refusal(MOCK_PASSWORD)).fields).toEqual({
        exhausted: true,
        retryInMs: MOCK_BACKOFF.refusalMs - 10_000,
      });
      jest.advanceTimersByTime(MOCK_BACKOFF.refusalMs - 10_000);
      expect(await api.unlockWithPassword(MOCK_PASSWORD)).toMatchObject({ locked: false });
    } finally {
      jest.useRealTimers();
    }
  });

  test("the mock's back-off is Rust's: as many failures, as long a refusal", async () => {
    const outcomeRs = await Bun.file(
      new URL('../../../os-auth/src/outcome.rs', import.meta.url),
    ).text();
    const constant = (name: string, type: string) => {
      const value = outcomeRs.match(new RegExp(`pub const ${name}: ${type} = ([\\d_]+);`))?.[1];
      expect(value, `Backoff::${name} in os-auth/src/outcome.rs`).toBeDefined();
      return Number(value?.replaceAll('_', ''));
    };
    expect(MOCK_BACKOFF).toEqual({
      failures: constant('FAILURES', 'u32'),
      refusalMs: constant('REFUSAL_MS', 'u64'),
    });
  });

  test('a new idle time is numbered and heard; a save that changes nothing is not', async () => {
    installMockIpc();
    await api.unlock();
    const heard: LockState[] = [];
    const unlisten = await onLockChanged((state) => heard.push(state));
    const settings = await api.settingsGet();
    await api.settingsSet({ ...settings, theme: 'light' });
    await api.settingsSet({ ...settings, autoLock: '5' });
    await settle();
    expect(heard).toEqual([await api.lockStatus()]);
    expect(heard[0]).toMatchObject({ locked: false, autoLockMinutes: 5, seq: 2 });
    unlisten();
  });

  test('on the PAM route a prompt finds no agent; where the OS prompts, the field is refused', async () => {
    installMockIpc({ auth: 'pam', os: 'linux' });
    expect(await outcome(() => api.unlock())).toBe(DESKTOP_ERROR_CODES.AUTH_UNAVAILABLE);
    const noAgent = await api.unlock().catch((e: unknown) => e);
    expect((noAgent as IpcError).error.fields).toEqual({ reason: 'no_agent' });
    expect((await api.lockStatus()).locked).toBe(true);
    clearMocks();

    installMockIpc({ os: 'linux' });
    expect((await api.appInfo()).auth.passwordField).toBe(false);
    const refused = await api.unlockWithPassword(MOCK_PASSWORD).catch((e: unknown) => e);
    expect((refused as IpcError).error).toMatchObject({
      code: DESKTOP_ERROR_CODES.AUTH_UNAVAILABLE,
      fields: { reason: 'use_system_prompt' },
    });
    expect((await api.lockStatus()).locked).toBe(true);
    expect(await api.unlock()).toMatchObject({ locked: false });
  });

  test('with the lock switched off, lock now leaves the app unlocked', async () => {
    installMockIpc();
    await api.unlock();
    const settings = await api.settingsGet();
    await api.settingsSet({ ...settings, lockEnabled: false });
    expect(await api.lockNow()).toMatchObject({ locked: false, autoLockMinutes: null });
  });

  test('the OS and the theme come from the options', async () => {
    installMockIpc({ os: 'windows', theme: 'light' });
    expect((await api.appInfo()).os).toBe('windows');
    expect((await api.appInfo()).sessionEvents).toEqual({ lock: true, sleep: true });
    expect((await api.settingsGet()).theme).toBe('light');
  });

  test('what the session tells comes from the options: both, one half, or nothing', async () => {
    const cases = [
      ['both', { lock: true, sleep: true }],
      ['lock', { lock: true, sleep: false }],
      ['sleep', { lock: false, sleep: true }],
      ['none', { lock: false, sleep: false }],
    ] as const;
    for (const [session, events] of cases) {
      installMockIpc({ session });
      expect((await api.appInfo()).sessionEvents, session).toEqual(events);
      clearMocks();
    }
  });

  test('an unknown command is refused as Tauri refuses it, not answered', async () => {
    installMockIpc();
    const { invoke } = await import('@tauri-apps/api/core');
    await expect(invoke('not_a_command')).rejects.toContain('not_a_command');
  });
});

/** Every tool the core runs, in its probe order (ToolId::ALL); the type check keeps it whole. */
const TOOL_IDS = [
  'restic',
  'kubectl',
  'helm',
  'git',
  'ssh',
  'cue',
] as const satisfies readonly ToolId[];
const everyTool: Exclude<ToolId, (typeof TOOL_IDS)[number]> extends never ? true : never = true;

describe('the toolchain the mock reports', () => {
  test('by default one tool is missing; with ?tools=found, every tool the core runs is found', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    expect((await api.toolchainStatus()).tools.some((tool) => tool.problem !== null)).toBe(true);
    clearMocks();
    installMockIpc({ opDelayMs: 0, tools: 'found' });
    await api.unlock();
    const found = await api.toolchainStatus();
    expect(everyTool && found.tools.map((tool) => tool.tool)).toEqual([...TOOL_IDS]);
    for (const tool of found.tools) {
      expect(tool.problem).toBeNull();
      expect(tool.path).not.toBeNull();
    }
  });
});

describe('mockOptionsFromUrl', () => {
  test('reads os, theme, auth and session', () => {
    expect(mockOptionsFromUrl('?os=macos&theme=system')).toEqual({ os: 'macos', theme: 'system' });
    expect(mockOptionsFromUrl('?auth=pam')).toEqual({ auth: 'pam' });
    expect(mockOptionsFromUrl('?session=none')).toEqual({ session: 'none' });
    expect(mockOptionsFromUrl('?tools=found')).toEqual({ tools: 'found' });
    expect(mockOptionsFromUrl('?vault=lost')).toEqual({ vault: 'lost' });
    expect(mockOptionsFromUrl('')).toEqual({});
  });

  test('refuses a value it does not know', () => {
    expect(() => mockOptionsFromUrl('?os=beos')).toThrow('os');
    expect(() => mockOptionsFromUrl('?theme=sepia')).toThrow('theme');
    expect(() => mockOptionsFromUrl('?auth=fingerprint')).toThrow('auth');
    expect(() => mockOptionsFromUrl('?session=hibernate')).toThrow('session');
    expect(() => mockOptionsFromUrl('?tools=some')).toThrow('tools');
    expect(() => mockOptionsFromUrl('?vault=found')).toThrow('vault');
  });
});
