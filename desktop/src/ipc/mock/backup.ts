// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Stateful in-memory mock handlers for D.11 Backups, export, and restore commands.

import type { BackupCheckExecuted } from '../generated/BackupCheckExecuted';
import type { BackupCheckForm } from '../generated/BackupCheckForm';
import type { BackupCheckPrepared } from '../generated/BackupCheckPrepared';
import type { BackupCreateExecuted } from '../generated/BackupCreateExecuted';
import type { BackupCreateForm } from '../generated/BackupCreateForm';
import type { BackupCreatePrepared } from '../generated/BackupCreatePrepared';
import type { BackupDisableExecuted } from '../generated/BackupDisableExecuted';
import type { BackupDisableForm } from '../generated/BackupDisableForm';
import type { BackupDisablePrepared } from '../generated/BackupDisablePrepared';
import type { BackupEnableExecuted } from '../generated/BackupEnableExecuted';
import type { BackupEnableForm } from '../generated/BackupEnableForm';
import type { BackupEnablePrepared } from '../generated/BackupEnablePrepared';
import type { BackupExportExecuted } from '../generated/BackupExportExecuted';
import type { BackupExportForm } from '../generated/BackupExportForm';
import type { BackupExportPrepared } from '../generated/BackupExportPrepared';
import type { BackupListReport } from '../generated/BackupListReport';
import type { BackupPruneExecuted } from '../generated/BackupPruneExecuted';
import type { BackupPruneForm } from '../generated/BackupPruneForm';
import type { BackupPrunePrepared } from '../generated/BackupPrunePrepared';
import type { BackupRepoSource } from '../generated/BackupRepoSource';
import type { BackupRestoreExecuted } from '../generated/BackupRestoreExecuted';
import type { BackupRestoreForm } from '../generated/BackupRestoreForm';
import type { BackupRestorePrepared } from '../generated/BackupRestorePrepared';
import type { BackupRunExecuted } from '../generated/BackupRunExecuted';
import type { BackupRunForm } from '../generated/BackupRunForm';
import type { BackupRunPrepared } from '../generated/BackupRunPrepared';
import type { BackupSetExecuted } from '../generated/BackupSetExecuted';
import type { BackupSetForm } from '../generated/BackupSetForm';
import type { BackupSetPrepared } from '../generated/BackupSetPrepared';
import type { BackupSnapshotDetail } from '../generated/BackupSnapshotDetail';
import type { BackupSnapshotRow } from '../generated/BackupSnapshotRow';
import type { BackupStatusReport } from '../generated/BackupStatusReport';
import type { BackupUnlockExecuted } from '../generated/BackupUnlockExecuted';
import type { BackupUnlockForm } from '../generated/BackupUnlockForm';
import type { BackupUnlockPrepared } from '../generated/BackupUnlockPrepared';
import { CORE_ERROR_CODES } from '../generated/core-errors';
import type { PlanView } from '../generated/PlanView';
import type { RestoreSchedulePolicy } from '../generated/RestoreSchedulePolicy';
import type { JsonValue } from '../generated/serde_json/JsonValue';
import type { UiError } from '../generated/UiError';
import type { Handler, MockOps } from './ops';

type Review = Omit<PlanView, 'opId' | 'expiresAtMs' | 'gesture'>;

export interface BackupMockBridge {
  readonly engine: MockOps;
  readonly live: <T>(
    args: unknown,
    answer: (target: string) => T,
    kind: string,
  ) => Promise<unknown>;
  readonly hasTarget: (target: string) => boolean;
  readonly storeRefusal: (target: string) => UiError;
  readonly trace: (kind: string, id: string) => void;
}

interface TargetBackupState {
  status: BackupStatusReport;
  snapshots: BackupSnapshotRow[];
  seq: number;
}

const VALID_SET_KEYS = new Set([
  'enabled',
  'at',
  'check',
  'check-depth',
  'timezone',
  'keep-daily',
  'keep-weekly',
  'keep-monthly',
  'enforce',
  'staging-mode',
  'failure-webhook',
  'deadline',
  'check-deadline',
  'cluster-name',
]);

const PROD_UID = '11111111-2222-3333-4444-555555555555';
const OTHER_UID = 'aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee';

const isRecord = (v: unknown): v is Record<string, unknown> =>
  typeof v === 'object' && v !== null && !Array.isArray(v);

const asArgsRecord = (raw: unknown): Record<string, unknown> | null => {
  if (!isRecord(raw) || !isRecord(raw.args)) return null;
  return raw.args;
};

function targetNotFound(target: string): UiError {
  return {
    code: CORE_ERROR_CODES.TARGET_NOT_FOUND,
    message: `target '${target}' not found`,
    help: null,
    causes: [],
    fields: {},
  };
}

function parseRepoSource(v: unknown): BackupRepoSource | null {
  if (!isRecord(v) || typeof v.kind !== 'string') return null;
  if (v.kind === 'cluster' && Object.keys(v).length === 1) return { kind: 'cluster' };
  if (v.kind === 'local' && Object.keys(v).length === 1) return { kind: 'local' };
  if (v.kind === 'custom' && typeof v.repo === 'string' && Object.keys(v).length === 2) {
    return { kind: 'custom', repo: v.repo };
  }
  return null;
}

function repoStringFor(state: TargetBackupState, target: string, source: BackupRepoSource): string {
  if (source.kind === 'custom') return source.repo;
  if (source.kind === 'local') return `/var/lib/apprafter/backups/${target}`;
  return state.status.config?.bucket ?? '';
}

function seedProdState(): TargetBackupState {
  return {
    seq: 3,
    status: {
      configured: true,
      enabled: true,
      config: {
        bucket: 's3:https://nbg1.your-objectstorage.com/apprafter-prod/clusters/prod-eu',
        clusterName: 'prod-eu',
        schedule: '0 3 * * *',
        scheduleHuman: 'daily at 03:00',
        checkSchedule: '0 6 * * 0',
        checkScheduleHuman: 'Sundays at 06:00',
        checkReadData: false,
        checkReadDataSubset: null,
        timeZone: 'Europe/Berlin',
        stagingMode: 'sequential',
        stagingSizeLimit: '10Gi',
        credentialSecret: 'apprafter-backup-creds',
        keepDaily: 7,
        keepWeekly: 4,
        keepMonthly: 6,
        enforce: 'check',
        failureWebhook: null,
        activeDeadlineSeconds: 3600,
        checkActiveDeadlineSeconds: 1800,
      },
      lastBackupJob: {
        name: 'apprafter-backup-289012',
        kind: 'backup',
        outcome: 'succeeded',
        detail: '2 claims, 4 secrets, 1.4 MiB',
        startTime: '2026-12-08T03:00:04Z',
        completionTime: '2026-12-08T03:01:49Z',
        podHint: null,
      },
      lastCheckJob: {
        name: 'apprafter-backup-check-288900',
        kind: 'check',
        outcome: 'succeeded',
        detail: 'no errors detected',
        startTime: '2026-12-06T06:00:03Z',
        completionTime: '2026-12-06T06:00:38Z',
        podHint: null,
      },
      activeJobName: null,
      runnerStatus: {
        lastSuccess: '2026-12-08T03:01:49Z',
        lastFailure: null,
        lastError: null,
        lastRunFormat: 'sequential',
        lastCheck: '2026-12-06T06:00:38Z',
        lastCheckResult: 'ok',
        lastCheckError: null,
        lastPrune: '2026-12-01T04:10:00Z',
        lastPruneBy: 'cli',
        lastPruneResult: 'pruned',
        lastPruneDetail: 'forgot 2 snapshots',
        repoStatsAt: '2026-12-08T03:01:55Z',
        repoBytes: 148_920_320,
        repoSnapshots: 6,
        repoBlobs: 412,
        repoPrevStatsAt: '2026-12-07T03:01:45Z',
        repoPrevBytes: 142_110_000,
        repoPrevSnapshots: 5,
        repoPrevBlobs: 398,
      },
      lastExternalPrune: '2026-12-01T04:10:00Z',
      healthyCondition: {
        condType: 'BackupHealthy',
        status: 'True',
        reason: 'LatestBackupSucceeded',
        message: 'Scheduled backup completed within target window.',
        lastTransitionTime: '2026-12-08T03:01:50Z',
        notEnforcedWarning: false,
      },
      retentionCondition: {
        condType: 'RetentionEnforced',
        status: 'True',
        reason: 'PolicyCheckMode',
        message:
          'Retention enforcement is set to check (operator pruning requires enforce=operator or manual prune).',
        lastTransitionTime: '2026-12-08T03:01:50Z',
        notEnforcedWarning: true,
      },
      clusterUid: PROD_UID,
    },
    snapshots: [
      {
        id: '9f8e7d6c5b4a32109876543210abcdef11112222',
        shortId: '9f8e7d6c',
        time: '2026-12-08T03:01:42Z',
        hostname: 'prod-eu',
        tags: [`${PROD_UID}-2026-12-08T03:00:00Z`],
        origin: 'this_cluster',
        clusterUid: PROD_UID,
        stagingMode: 'sequential',
        partCount: 4,
        complete: true,
        details: {
          platformVersion: '0.2.85',
          namespaces: ['web', 'api'],
          appCount: 2,
          claimCount: 2,
          uncapturedClaimCount: 0,
        },
      },
      {
        id: '7c6b5a49382716059f8e7d6c5b4a321098765432',
        shortId: '7c6b5a49',
        time: '2026-12-07T03:01:20Z',
        hostname: 'prod-eu',
        tags: [`${PROD_UID}-2026-12-07T03:00:00Z`],
        origin: 'this_cluster',
        clusterUid: PROD_UID,
        stagingMode: 'monolithic',
        partCount: 1,
        complete: true,
        details: {
          platformVersion: '0.2.85',
          namespaces: ['web', 'api'],
          appCount: 2,
          claimCount: 2,
          uncapturedClaimCount: 0,
        },
      },
      {
        id: '5a49382716050493827160504938271605049382',
        shortId: '5a493827',
        time: '2026-12-05T03:01:10Z',
        hostname: 'legacy-eu',
        tags: [`${OTHER_UID}-2026-12-05T03:00:00Z`],
        origin: 'other_cluster',
        clusterUid: OTHER_UID,
        stagingMode: 'monolithic',
        partCount: 1,
        complete: true,
        details: {
          platformVersion: '0.2.84',
          namespaces: ['billing'],
          appCount: 1,
          claimCount: 1,
          uncapturedClaimCount: 0,
        },
      },
    ],
  };
}

function unconfiguredState(): TargetBackupState {
  return {
    seq: 1,
    status: {
      configured: false,
      enabled: false,
      config: null,
      lastBackupJob: null,
      lastCheckJob: null,
      activeJobName: null,
      runnerStatus: null,
      lastExternalPrune: null,
      healthyCondition: null,
      retentionCondition: null,
      clusterUid: '22222222-3333-4444-5555-666666666666',
    },
    snapshots: [],
  };
}

export function backupHandlers(bridge: BackupMockBridge): Record<string, Handler> {
  const byTarget = new Map<string, TargetBackupState>([
    ['prod-eu', seedProdState()],
    ['staging', unconfiguredState()],
  ]);

  const getState = (target: string): TargetBackupState => {
    let s = byTarget.get(target);
    if (s === undefined) {
      s = unconfiguredState();
      byTarget.set(target, s);
    }
    return s;
  };

  const startOp = (target: string, traceName: string, run: () => JsonValue): Promise<number> => {
    const opId = bridge.engine.startRead(`backup · ${target}`, target, {
      end: () => {
        if (!bridge.hasTarget(target)) {
          return { error: bridge.storeRefusal(target) };
        }
        return { result: run() };
      },
    });
    bridge.trace(traceName, String(opId));
    return Promise.resolve(opId);
  };

  const holdPlan = (
    target: string,
    review: Review,
    destructive: boolean,
    execute: () => JsonValue,
  ): PlanView =>
    bridge.engine.registerPlan(
      review,
      {
        end: () => {
          if (!bridge.hasTarget(target)) {
            return { error: targetNotFound(target) };
          }
          return { result: execute() };
        },
      },
      destructive ? 'os' : undefined,
    );

  return {
    backup_status: (args) =>
      bridge.live(args, (target) => structuredClone(getState(target).status), 'backup-status'),

    op_start_backup_list: (raw) => {
      const a = asArgsRecord(raw);
      const source = a !== null ? parseRepoSource(a.source) : null;
      if (
        a === null ||
        typeof a.target !== 'string' ||
        source === null ||
        typeof a.details !== 'boolean' ||
        typeof a.allClusters !== 'boolean'
      ) {
        return Promise.reject('invalid args for op_start_backup_list');
      }
      const target = a.target;
      const allClusters = a.allClusters;
      const details = a.details;
      return startOp(target, 'backup-list', () => {
        const s = getState(target);
        const repo = repoStringFor(s, target, source);
        const visible = allClusters
          ? s.snapshots
          : s.snapshots.filter((row) => row.origin !== 'other_cluster');
        const hiddenOther = allClusters
          ? 0
          : s.snapshots.filter((row) => row.origin === 'other_cluster').length;
        const report: BackupListReport = {
          repo,
          thisClusterUid: s.status.clusterUid,
          allClusters,
          snapshots: visible.map((row) => ({
            ...row,
            details: details ? row.details : null,
          })),
          hiddenOtherClusterCount: hiddenOther,
          containsLegacy: visible.some((r) => r.origin === 'legacy'),
        };
        return report as unknown as JsonValue;
      });
    },

    op_start_backup_show: (raw) => {
      const a = asArgsRecord(raw);
      const source = a !== null ? parseRepoSource(a.source) : null;
      if (
        a === null ||
        typeof a.target !== 'string' ||
        source === null ||
        (a.snapshot !== null && typeof a.snapshot !== 'string')
      ) {
        return Promise.reject('invalid args for op_start_backup_show');
      }
      const target = a.target;
      const requested =
        typeof a.snapshot === 'string' && a.snapshot.trim() !== '' ? a.snapshot : null;
      return startOp(target, 'backup-show', () => {
        const s = getState(target);
        const row =
          (requested !== null
            ? s.snapshots.find(
                (r) => r.id === requested || r.shortId === requested || r.id.startsWith(requested),
              )
            : s.snapshots[0]) ?? s.snapshots[0];
        const snapId = row?.id ?? 'aaaaaaaa11111111bbbbbbbb22222222cccccccc';
        const shortId = row?.shortId ?? 'aaaaaaaa';
        const detail: BackupSnapshotDetail = {
          repo: repoStringFor(s, target, source),
          snapshotId: snapId,
          shortId,
          time: row?.time ?? '2026-12-08T03:01:42Z',
          sizeBytes: 148_920_320,
          manifestVersion: 2,
          clusterId: row?.hostname ?? target,
          createdAt: row?.time ?? '2026-12-08T03:01:42Z',
          platformVersion: row?.details?.platformVersion ?? '0.2.85',
          namespaces: row?.details?.namespaces ?? ['web', 'api'],
          secretNamespaces: ['web', 'api'],
          secretFileCount: 4,
          resources: [
            {
              namespace: 'web',
              kind: 'Application',
              name: 'landing',
              claimType: null,
              noData: false,
            },
            {
              namespace: 'api',
              kind: 'ResourceClaim',
              name: 'orders-db',
              claimType: 'pg',
              noData: false,
            },
          ],
          passedOverUnfinished: [],
        };
        return detail as unknown as JsonValue;
      });
    },

    op_start_backup_enable_prepare: (raw) => {
      const a = asArgsRecord(raw);
      if (
        a === null ||
        typeof a.target !== 'string' ||
        typeof a.bucket !== 'string' ||
        typeof a.timezone !== 'string' ||
        typeof a.iHaveSavedCredentials !== 'boolean' ||
        typeof a.runInitialBackup !== 'boolean'
      ) {
        return Promise.reject('invalid args for op_start_backup_enable_prepare');
      }
      const form = a as unknown as BackupEnableForm;
      const target = form.target;
      return startOp(target, 'backup-enable-prepare', () => {
        if (!form.iHaveSavedCredentials) {
          const refused: BackupEnablePrepared = {
            prepare: 'refused',
            why: { why: 'dr_confirmation_required' },
          };
          return refused as unknown as JsonValue;
        }
        if (form.bucket.trim() === '') {
          const refused: BackupEnablePrepared = {
            prepare: 'refused',
            why: { why: 'invalid_input', detail: 'bucket cannot be empty.' },
          };
          return refused as unknown as JsonValue;
        }
        const endpointHost = (form.endpoint ?? 'nbg1.your-objectstorage.com')
          .replace(/^https?:\/\//, '')
          .replace(/\/+$/, '');
        const bucketUrl = form.bucket.startsWith('s3:')
          ? form.bucket
          : `s3:https://${endpointHost}/${form.bucket}${form.prefix ? `/${form.prefix}` : ''}`;
        const secretName = form.credentialName ?? 'apprafter-backup-creds';
        const clusterName = form.clusterName ?? target;
        const plan = holdPlan(
          target,
          {
            class: 'bounded',
            title: `Enable scheduled backups · ${target}`,
            target,
            changes: [
              {
                kind: 'SealedSecret',
                object: `apprafter-system/${secretName}`,
                action: 'create',
                detail: 'Seal S3 and restic repository credentials',
              },
              {
                kind: 'PlatformStack',
                object: 'apprafter-system/default',
                action: 'update',
                detail: `Enable scheduled backup to ${bucketUrl}`,
              },
            ],
          },
          false,
          () => {
            const s = getState(target);
            s.seq += 1;
            const at = form.at ?? '03:00';
            const check = form.check ?? '06:00';
            s.status = {
              ...s.status,
              configured: true,
              enabled: true,
              config: {
                bucket: bucketUrl,
                clusterName,
                schedule: `0 ${at.split(':')[0] ?? '3'} * * *`,
                scheduleHuman: `daily at ${at}`,
                checkSchedule: `0 ${check.split(':')[0] ?? '6'} * * 0`,
                checkScheduleHuman: `Sundays at ${check}`,
                checkReadData: false,
                checkReadDataSubset: null,
                timeZone: form.timezone,
                stagingMode: form.stagingMode ?? 'sequential',
                stagingSizeLimit: null,
                credentialSecret: secretName,
                keepDaily: form.keepDaily ?? 7,
                keepWeekly: form.keepWeekly ?? 4,
                keepMonthly: form.keepMonthly ?? 6,
                enforce: form.enforce ?? 'check',
                failureWebhook: form.failureWebhook ?? null,
                activeDeadlineSeconds: 3600,
                checkActiveDeadlineSeconds: 1800,
              },
            };
            const out: BackupEnableExecuted = {
              outcome: 'enabled',
              bucket: bucketUrl,
              credentialSecret: secretName,
              sealedSecret: true,
              initialJobName: form.runInitialBackup ? `apprafter-backup-manual-${s.seq}` : null,
              initialBackupNote: form.runInitialBackup ? 'Initial backup job started.' : null,
            };
            return out as unknown as JsonValue;
          },
        );
        const ready: BackupEnablePrepared = {
          prepare: 'ready',
          bucket: bucketUrl,
          credentialSecret: secretName,
          willSealSecret: true,
          scheduleHuman: `daily at ${form.at ?? '03:00'}`,
          checkScheduleHuman: `Sundays at ${form.check ?? '06:00'}`,
          plan,
        };
        return ready as unknown as JsonValue;
      });
    },

    op_start_backup_disable_prepare: (raw) => {
      const a = asArgsRecord(raw);
      if (a === null || typeof a.target !== 'string' || Object.keys(a).length !== 1) {
        return Promise.reject('invalid args for op_start_backup_disable_prepare');
      }
      const { target } = a as unknown as BackupDisableForm;
      return startOp(target, 'backup-disable-prepare', () => {
        const s = getState(target);
        if (!s.status.configured) {
          const refused: BackupDisablePrepared = {
            prepare: 'refused',
            why: { why: 'not_configured' },
          };
          return refused as unknown as JsonValue;
        }
        if (!s.status.enabled) {
          const refused: BackupDisablePrepared = {
            prepare: 'refused',
            why: { why: 'already_disabled' },
          };
          return refused as unknown as JsonValue;
        }
        const plan = holdPlan(
          target,
          {
            class: 'bounded',
            title: `Disable scheduled backups · ${target}`,
            target,
            changes: [
              {
                kind: 'PlatformStack',
                object: 'apprafter-system/default',
                action: 'update',
                detail: 'Set spec.backup.enabled=false (snapshots preserved)',
              },
            ],
          },
          false,
          () => {
            s.status = { ...s.status, enabled: false };
            const out: BackupDisableExecuted = { outcome: 'disabled' };
            return out as unknown as JsonValue;
          },
        );
        const ready: BackupDisablePrepared = {
          prepare: 'ready',
          bucket: s.status.config?.bucket ?? null,
          plan,
        };
        return ready as unknown as JsonValue;
      });
    },

    op_start_backup_set_prepare: (raw) => {
      const a = asArgsRecord(raw);
      if (
        a === null ||
        typeof a.target !== 'string' ||
        typeof a.key !== 'string' ||
        typeof a.value !== 'string' ||
        Object.keys(a).length !== 3
      ) {
        return Promise.reject('invalid args for op_start_backup_set_prepare');
      }
      const { target, key, value } = a as unknown as BackupSetForm;
      return startOp(target, 'backup-set-prepare', () => {
        const s = getState(target);
        if (!s.status.configured || s.status.config === null) {
          const refused: BackupSetPrepared = {
            prepare: 'refused',
            why: { why: 'not_configured' },
          };
          return refused as unknown as JsonValue;
        }
        if (!VALID_SET_KEYS.has(key) || value.trim() === '') {
          const refused: BackupSetPrepared = {
            prepare: 'refused',
            why: { why: 'invalid_input', detail: `unsupported or empty backup setting ${key}` },
          };
          return refused as unknown as JsonValue;
        }
        const trimmed = value.trim();
        const plan = holdPlan(
          target,
          {
            class: 'bounded',
            title: `Update backup ${key} -> ${trimmed}`,
            target,
            changes: [
              {
                kind: 'PlatformStack',
                object: 'apprafter-system/default',
                action: 'update',
                detail: `${key} = ${trimmed}`,
              },
            ],
          },
          false,
          () => {
            const cfg = s.status.config;
            if (cfg !== null) {
              if (key === 'enabled') s.status = { ...s.status, enabled: trimmed === 'true' };
              else if (key === 'keep-daily') cfg.keepDaily = Number(trimmed);
              else if (key === 'keep-weekly') cfg.keepWeekly = Number(trimmed);
              else if (key === 'keep-monthly') cfg.keepMonthly = Number(trimmed);
              else if (key === 'timezone') cfg.timeZone = trimmed;
              else if (key === 'enforce') cfg.enforce = trimmed;
              else if (key === 'staging-mode') cfg.stagingMode = trimmed;
              else if (key === 'staging-size-limit') cfg.stagingSizeLimit = trimmed;
              else if (key === 'cluster-name') cfg.clusterName = trimmed;
              else if (key === 'at') cfg.scheduleHuman = `daily at ${trimmed}`;
              else if (key === 'check') cfg.checkScheduleHuman = `daily at ${trimmed}`;
              else if (key === 'check-depth') cfg.checkReadData = trimmed === 'full';
            }
            const out: BackupSetExecuted = { outcome: 'updated', key, value: trimmed };
            return out as unknown as JsonValue;
          },
        );
        const ready: BackupSetPrepared = {
          prepare: 'ready',
          key,
          value: trimmed,
          plan,
        };
        return ready as unknown as JsonValue;
      });
    },

    op_start_backup_run_prepare: (raw) => {
      const a = asArgsRecord(raw);
      if (
        a === null ||
        typeof a.target !== 'string' ||
        typeof a.wait !== 'boolean' ||
        (a.timeoutMinutes !== null && typeof a.timeoutMinutes !== 'number')
      ) {
        return Promise.reject('invalid args for op_start_backup_run_prepare');
      }
      const form = a as unknown as BackupRunForm;
      const target = form.target;
      return startOp(target, 'backup-run-prepare', () => {
        const s = getState(target);
        if (!s.status.configured) {
          const refused: BackupRunPrepared = {
            prepare: 'refused',
            why: { why: 'cron_job_missing' },
          };
          return refused as unknown as JsonValue;
        }
        const timeoutMinutes = form.timeoutMinutes ?? 60;
        const plan = holdPlan(
          target,
          {
            class: 'bounded',
            title: `Trigger scheduled backup · ${target}`,
            target,
            changes: [
              {
                kind: 'Job',
                object: 'apprafter-system/apprafter-backup-manual',
                action: 'create',
                detail: 'Trigger immediate Job from CronJob apprafter-backup',
              },
            ],
          },
          false,
          () => {
            s.seq += 1;
            const jobName = `apprafter-backup-manual-${s.seq}`;
            const now = '2026-12-09T12:00:00Z';
            s.status = {
              ...s.status,
              lastBackupJob: {
                name: jobName,
                kind: 'backup',
                outcome: 'succeeded',
                detail: 'Manual scheduled backup completed',
                startTime: now,
                completionTime: '2026-12-09T12:00:45Z',
                podHint: null,
              },
            };
            s.snapshots.unshift({
              id: `d11run${String(s.seq).padStart(4, '0')}11112222333344445555666677778888`,
              shortId: `d11run${s.seq}`,
              time: '2026-12-09T12:00:45Z',
              hostname: target,
              tags: [`${s.status.clusterUid ?? PROD_UID}-2026-12-09T12:00:00Z`],
              origin: 'this_cluster',
              clusterUid: s.status.clusterUid,
              stagingMode: 'sequential',
              partCount: 3,
              complete: true,
              details: {
                platformVersion: '0.2.85',
                namespaces: ['web', 'api'],
                appCount: 2,
                claimCount: 2,
                uncapturedClaimCount: 0,
              },
            });
            const out: BackupRunExecuted = {
              outcome: 'triggered',
              jobName,
              waited: form.wait,
              succeeded: form.wait ? true : null,
              detail: form.wait ? 'Completed cleanly' : 'Dispatched manual backup Job.',
            };
            return out as unknown as JsonValue;
          },
        );
        const ready: BackupRunPrepared = {
          prepare: 'ready',
          suspendedSchedule: !s.status.enabled,
          wait: form.wait,
          timeoutMinutes,
          plan,
        };
        return ready as unknown as JsonValue;
      });
    },

    op_start_backup_create_prepare: (raw) => {
      const a = asArgsRecord(raw);
      if (
        a === null ||
        typeof a.target !== 'string' ||
        !Array.isArray(a.namespaces) ||
        typeof a.select !== 'boolean' ||
        (a.repo !== null && typeof a.repo !== 'string') ||
        (a.stagingMode !== 'monolithic' && a.stagingMode !== 'sequential')
      ) {
        return Promise.reject('invalid args for op_start_backup_create_prepare');
      }
      const form = a as unknown as BackupCreateForm;
      const target = form.target;
      return startOp(target, 'backup-create-prepare', () => {
        const s = getState(target);
        const repo =
          form.repo && form.repo.trim() !== ''
            ? form.repo.trim()
            : `/var/lib/apprafter/backups/${target}`;
        const namespaces = form.namespaces.length > 0 ? form.namespaces : ['web', 'api'];
        const plan = holdPlan(
          target,
          {
            class: 'bounded',
            title: `Create on-demand snapshot · ${target}`,
            target,
            changes: [
              {
                kind: 'ResticSnapshot',
                object: repo,
                action: 'create',
                detail: `Stage (${form.stagingMode}) and push ${namespaces.join(', ')}`,
              },
            ],
          },
          false,
          () => {
            s.seq += 1;
            const snapId = `c2ea${String(s.seq).padStart(4, '0')}aaaaaaaa111122223333444455556666`;
            s.snapshots.unshift({
              id: snapId,
              shortId: `c2ea${String(s.seq).padStart(4, '0')}`,
              time: '2026-12-09T12:15:00Z',
              hostname: target,
              tags: [`${s.status.clusterUid ?? PROD_UID}-2026-12-09T12:15:00Z`],
              origin: 'this_cluster',
              clusterUid: s.status.clusterUid,
              stagingMode: form.stagingMode,
              partCount: form.stagingMode === 'sequential' ? 2 : 1,
              complete: true,
              details: {
                platformVersion: '0.2.85',
                namespaces,
                appCount: namespaces.length,
                claimCount: 1,
                uncapturedClaimCount: 0,
              },
            });
            const out: BackupCreateExecuted = {
              outcome: 'created',
              repo,
              snapshotId: snapId,
              namespaces,
              uncapturedWarnings: [],
            };
            return out as unknown as JsonValue;
          },
        );
        const ready: BackupCreatePrepared = {
          prepare: 'ready',
          repo,
          namespaces,
          plan,
        };
        return ready as unknown as JsonValue;
      });
    },

    op_start_backup_export_prepare: (raw) => {
      const a = asArgsRecord(raw);
      if (
        a === null ||
        typeof a.target !== 'string' ||
        !Array.isArray(a.namespaces) ||
        typeof a.select !== 'boolean' ||
        (a.outDir !== null && typeof a.outDir !== 'string')
      ) {
        return Promise.reject('invalid args for op_start_backup_export_prepare');
      }
      const form = a as unknown as BackupExportForm;
      const target = form.target;
      return startOp(target, 'backup-export-prepare', () => {
        const outDir =
          form.outDir && form.outDir.trim() !== ''
            ? form.outDir.trim()
            : `/var/lib/apprafter/backups/${target}-export`;
        const namespaces = form.namespaces.length > 0 ? form.namespaces : ['web', 'api'];
        const plan = holdPlan(
          target,
          {
            class: 'bounded',
            title: `Export unencrypted bundle · ${target}`,
            target,
            changes: [
              {
                kind: 'ExportBundle',
                object: outDir,
                action: 'create',
                detail: `Write CRs, plaintext secrets, and claim dumps for ${namespaces.join(', ')}`,
              },
            ],
          },
          false,
          () => {
            const out: BackupExportExecuted = {
              outcome: 'exported',
              outDir,
              namespaces,
              claimCount: 2,
              extractedCount: 2,
              uncapturedWarnings: [],
            };
            return out as unknown as JsonValue;
          },
        );
        const ready: BackupExportPrepared = {
          prepare: 'ready',
          outDir,
          namespaces,
          plan,
        };
        return ready as unknown as JsonValue;
      });
    },

    op_start_backup_check_prepare: (raw) => {
      const a = asArgsRecord(raw);
      const source = a !== null ? parseRepoSource(a.source) : null;
      if (
        a === null ||
        typeof a.target !== 'string' ||
        source === null ||
        typeof a.readData !== 'boolean'
      ) {
        return Promise.reject('invalid args for op_start_backup_check_prepare');
      }
      const form = a as unknown as BackupCheckForm;
      const target = form.target;
      return startOp(target, 'backup-check-prepare', () => {
        const s = getState(target);
        const repo = repoStringFor(s, target, source);
        if (repo === '') {
          const refused: BackupCheckPrepared = {
            prepare: 'refused',
            why: {
              why: 'repo_or_creds_missing',
              detail: 'no backup repository configured for cluster',
            },
          };
          return refused as unknown as JsonValue;
        }
        const plan = holdPlan(
          target,
          {
            class: 'bounded',
            title: `Verify repository · ${target}`,
            target,
            changes: [
              {
                kind: 'ResticCheck',
                object: repo,
                action: 'update',
                detail: form.readData
                  ? 'Check packs + read all data blobs'
                  : 'Check repository index & metadata',
              },
            ],
          },
          false,
          () => {
            if (s.status.runnerStatus !== null) {
              s.status.runnerStatus.lastCheck = '2026-12-09T12:20:00Z';
              s.status.runnerStatus.lastCheckResult = 'ok';
            }
            const out: BackupCheckExecuted = {
              outcome: 'passed',
              repo,
              readData: form.readData,
              snapshotsCount: s.snapshots.length,
              totalSizeBytes: 148_920_320,
            };
            return out as unknown as JsonValue;
          },
        );
        const ready: BackupCheckPrepared = {
          prepare: 'ready',
          repo,
          readData: form.readData,
          plan,
        };
        return ready as unknown as JsonValue;
      });
    },

    op_start_backup_unlock_prepare: (raw) => {
      const a = asArgsRecord(raw);
      const source = a !== null ? parseRepoSource(a.source) : null;
      if (a === null || typeof a.target !== 'string' || source === null) {
        return Promise.reject('invalid args for op_start_backup_unlock_prepare');
      }
      const form = a as unknown as BackupUnlockForm;
      const target = form.target;
      return startOp(target, 'backup-unlock-prepare', () => {
        const s = getState(target);
        const repo = repoStringFor(s, target, source);
        if (repo === '') {
          const refused: BackupUnlockPrepared = {
            prepare: 'refused',
            why: {
              why: 'repo_or_creds_missing',
              detail: 'no backup repository configured for cluster',
            },
          };
          return refused as unknown as JsonValue;
        }
        const plan = holdPlan(
          target,
          {
            class: 'bounded',
            title: `Remove stale restic locks · ${target}`,
            target,
            changes: [
              {
                kind: 'ResticLock',
                object: repo,
                action: 'delete',
                detail: 'Remove stale locks older than restic lease TTL',
              },
            ],
          },
          false,
          () => {
            const out: BackupUnlockExecuted = { outcome: 'unlocked', repo };
            return out as unknown as JsonValue;
          },
        );
        const ready: BackupUnlockPrepared = {
          prepare: 'ready',
          repo,
          plan,
        };
        return ready as unknown as JsonValue;
      });
    },

    op_start_backup_prune_prepare: (raw) => {
      const a = asArgsRecord(raw);
      const source = a !== null ? parseRepoSource(a.source) : null;
      if (a === null || typeof a.target !== 'string' || source === null) {
        return Promise.reject('invalid args for op_start_backup_prune_prepare');
      }
      const form = a as unknown as BackupPruneForm;
      const target = form.target;
      return startOp(target, 'backup-prune-prepare', () => {
        const s = getState(target);
        const repo = repoStringFor(s, target, source);
        if (repo === '') {
          const refused: BackupPrunePrepared = {
            prepare: 'refused',
            why: {
              why: 'repo_or_creds_missing',
              detail: 'no backup repository configured for cluster',
            },
          };
          return refused as unknown as JsonValue;
        }
        const keepDaily = form.keepDaily ?? s.status.config?.keepDaily ?? 7;
        const keepWeekly = form.keepWeekly ?? s.status.config?.keepWeekly ?? 4;
        const keepMonthly = form.keepMonthly ?? s.status.config?.keepMonthly ?? 6;
        const timezone = form.timezone ?? s.status.config?.timeZone ?? 'UTC';
        const forgetRuns = Math.max(0, s.snapshots.length - 1);
        const plan = holdPlan(
          target,
          {
            class: 'destructive',
            title: `Prune snapshots · ${target}`,
            target,
            changes: [
              {
                kind: 'ResticRetention',
                object: repo,
                action: 'delete',
                detail: `Forget ${forgetRuns} old run(s) under ${keepDaily}d/${keepWeekly}w/${keepMonthly}m (${timezone})`,
              },
            ],
          },
          true,
          () => {
            const removed = s.snapshots.length > 1 ? s.snapshots.splice(1) : [];
            const out: BackupPruneExecuted = {
              outcome: removed.length > 0 ? 'pruned' : 'nothing_to_prune',
              repo,
              forgotSnapshots: removed.length,
              forgotRuns: removed.length,
              keptRuns: s.snapshots.length,
              unfinishedRuns: 0,
              lastPruneStamped: '2026-12-09T12:25:00Z',
            };
            return out as unknown as JsonValue;
          },
        );
        const ready: BackupPrunePrepared = {
          prepare: 'ready',
          repo,
          keptRuns: Math.min(1, s.snapshots.length),
          forgetRuns,
          forgetSnapshots: forgetRuns,
          unfinishedRuns: 0,
          keepDaily,
          keepWeekly,
          keepMonthly,
          timezone,
          plan,
        };
        return ready as unknown as JsonValue;
      });
    },

    op_start_backup_restore_prepare: (raw) => {
      const a = asArgsRecord(raw);
      const source = a !== null ? parseRepoSource(a.source) : null;
      if (
        a === null ||
        typeof a.target !== 'string' ||
        source === null ||
        typeof a.dataOnly !== 'boolean' ||
        typeof a.reprovision !== 'boolean' ||
        (a.snapshot !== null && typeof a.snapshot !== 'string') ||
        (a.schedulePolicy !== null &&
          a.schedulePolicy !== 'keep' &&
          a.schedulePolicy !== 'discard') ||
        (a.destTarget !== undefined && a.destTarget !== null && typeof a.destTarget !== 'string') ||
        (a.serverType !== undefined && a.serverType !== null && typeof a.serverType !== 'string')
      ) {
        return Promise.reject('invalid args for op_start_backup_restore_prepare');
      }
      const form = a as unknown as BackupRestoreForm;
      const target = form.target;
      const destTarget =
        form.destTarget !== undefined && form.destTarget !== null && form.destTarget.trim() !== ''
          ? form.destTarget.trim()
          : target;
      const serverType =
        form.serverType !== undefined && form.serverType !== null && form.serverType.trim() !== ''
          ? form.serverType.trim()
          : null;
      return startOp(destTarget, 'backup-restore-prepare', () => {
        const s = getState(target);
        if (form.reprovision && form.dataOnly) {
          const refused: BackupRestorePrepared = {
            prepare: 'refused',
            why: { why: 'conflicting_modes' },
          };
          return refused as unknown as JsonValue;
        }
        const repo = repoStringFor(s, target, source);
        if (repo === '') {
          const refused: BackupRestorePrepared = {
            prepare: 'refused',
            why: { why: 'repo_or_creds_missing', detail: 'no repository configured for restore' },
          };
          return refused as unknown as JsonValue;
        }
        if (!form.dataOnly && form.schedulePolicy === null) {
          const refused: BackupRestorePrepared = {
            prepare: 'refused',
            why: { why: 'schedule_choice_required' },
          };
          return refused as unknown as JsonValue;
        }
        const snapshot =
          form.snapshot && form.snapshot.trim() !== '' ? form.snapshot.trim() : 'latest';
        const policy: RestoreSchedulePolicy = form.schedulePolicy ?? 'discard';
        const replaySteps = [
          'Fetch & unpack backup snapshot',
          'Restore imported TLS certificates',
          'Apply PlatformStack configuration',
          'Ensure target namespaces',
          'Restore & re-seal SourceCredentials',
          'Apply Applications gated (replicas=0)',
          'Wait for ResourceClaims ready',
          'Load database, volume, Redis & JetStream data',
          'Re-seal user Secrets',
          'Resume workloads',
        ];
        const steps = form.dataOnly
          ? [
              'Fetch & unpack backup snapshot',
              'Wait for ResourceClaims ready',
              'Suspend workloads for data-only load',
              'Load database, volume, Redis & JetStream data',
              'Resume workloads',
            ]
          : form.reprovision
            ? ['Reprovision target', ...replaySteps]
            : replaySteps;
        const changes = [
          ...(form.reprovision
            ? [
                {
                  kind: 'ClusterReprovision',
                  object: `${destTarget} (${serverType ?? 'configured SKU'})`,
                  action: 'replace' as const,
                  detail: `Provision fresh Hetzner Cloud node (${serverType ?? 'default SKU'}), fetch kubeconfig, and bootstrap PlatformStack`,
                },
              ]
            : []),
          {
            kind: 'ClusterRestore',
            object: `${destTarget} <- ${repo} (${snapshot})`,
            action: 'replace' as const,
            detail: form.dataOnly
              ? 'Quiesce workloads, reload claim data only, and resume workloads'
              : 'Restore CRs, secrets, certs, and native data onto cluster',
          },
        ];
        const plan = holdPlan(
          destTarget,
          {
            class: 'destructive',
            title: form.reprovision
              ? `Reprovision & restore · ${destTarget}`
              : `${form.dataOnly ? 'Data-only' : 'Full'} restore · ${destTarget}`,
            target: destTarget,
            changes,
          },
          true,
          () => {
            const destState = getState(destTarget);
            if (!form.dataOnly && policy === 'discard') {
              destState.status = { ...destState.status, enabled: false };
            }
            const out: BackupRestoreExecuted = {
              outcome: 'restored',
              repo,
              snapshotId: snapshot === 'latest' ? (s.snapshots[0]?.id ?? 'latest') : snapshot,
              dataOnly: form.dataOnly,
              namespaces: ['web', 'api'],
              appsResumed: 2,
              certsRestored: form.dataOnly ? 0 : 1,
              scheduleNote: form.dataOnly
                ? 'Data-only restore left backup schedule untouched.'
                : policy === 'keep'
                  ? 'Inherited source backup schedule enabled.'
                  : 'Replayed source backup configuration with enabled=false.',
              warnings: [],
            };
            return out as unknown as JsonValue;
          },
        );
        const ready: BackupRestorePrepared = {
          prepare: 'ready',
          repo,
          snapshot,
          dataOnly: form.dataOnly,
          schedulePolicy: policy,
          steps,
          plan,
        };
        return ready as unknown as JsonValue;
      });
    },
  };
}
