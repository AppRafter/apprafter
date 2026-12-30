// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Human-readable labels, byte formatters, `backup set` key metadata, and outcome copy (D.11 / WI-1207).

import type { BackupCheckExecuted } from '../../ipc/generated/BackupCheckExecuted';
import type { BackupCreateExecuted } from '../../ipc/generated/BackupCreateExecuted';
import type { BackupDisableExecuted } from '../../ipc/generated/BackupDisableExecuted';
import type { BackupEnableExecuted } from '../../ipc/generated/BackupEnableExecuted';
import type { BackupExportExecuted } from '../../ipc/generated/BackupExportExecuted';
import type { BackupJobOutcomeKind } from '../../ipc/generated/BackupJobOutcomeKind';
import type { BackupPruneExecuted } from '../../ipc/generated/BackupPruneExecuted';
import type { BackupRepoSource } from '../../ipc/generated/BackupRepoSource';
import type { BackupRestoreExecuted } from '../../ipc/generated/BackupRestoreExecuted';
import type { BackupRunExecuted } from '../../ipc/generated/BackupRunExecuted';
import type { BackupSetExecuted } from '../../ipc/generated/BackupSetExecuted';
import type { BackupUnlockExecuted } from '../../ipc/generated/BackupUnlockExecuted';
import type { NoBackupCreate } from '../../ipc/generated/NoBackupCreate';
import type { NoBackupDisable } from '../../ipc/generated/NoBackupDisable';
import type { NoBackupEnable } from '../../ipc/generated/NoBackupEnable';
import type { NoBackupExport } from '../../ipc/generated/NoBackupExport';
import type { NoBackupMaintenance } from '../../ipc/generated/NoBackupMaintenance';
import type { NoBackupPrune } from '../../ipc/generated/NoBackupPrune';
import type { NoBackupRestore } from '../../ipc/generated/NoBackupRestore';
import type { NoBackupRun } from '../../ipc/generated/NoBackupRun';
import type { NoBackupSet } from '../../ipc/generated/NoBackupSet';
import type { SnapshotOriginKind } from '../../ipc/generated/SnapshotOriginKind';

export interface OutcomeMessage {
  readonly tone: 'ok' | 'warn' | 'err' | 'info';
  readonly title: string;
  readonly detail: string;
}

export interface BackupSetKeySpec {
  readonly key: string;
  readonly label: string;
  readonly hint: string;
  readonly example: string;
  readonly options?: readonly string[];
}

export const BACKUP_SET_KEY_SPECS: readonly BackupSetKeySpec[] = [
  {
    key: 'enabled',
    label: 'Enabled',
    hint: 'true or false',
    example: 'true',
    options: ['true', 'false'],
  },
  { key: 'at', label: 'Daily backup time', hint: 'HH:MM or cron', example: '03:00' },
  { key: 'check', label: 'Verify schedule', hint: 'HH:MM, cron, or off', example: '06:00' },
  {
    key: 'check-depth',
    label: 'Verify depth',
    hint: 'metadata or full',
    example: 'metadata',
    options: ['metadata', 'full'],
  },
  { key: 'timezone', label: 'IANA timezone', hint: 'Valid IANA zone', example: 'Europe/Berlin' },
  { key: 'keep-daily', label: 'Keep daily', hint: 'Positive integer >= 1', example: '7' },
  { key: 'keep-weekly', label: 'Keep weekly', hint: 'Integer >= 0', example: '4' },
  { key: 'keep-monthly', label: 'Keep monthly', hint: 'Integer >= 0', example: '6' },
  {
    key: 'enforce',
    label: 'Retention enforce',
    hint: 'check, cluster, or operator',
    example: 'operator',
    options: ['check', 'cluster', 'operator'],
  },
  {
    key: 'staging-mode',
    label: 'Staging mode',
    hint: 'monolithic or sequential',
    example: 'sequential',
    options: ['monolithic', 'sequential'],
  },
  {
    key: 'staging-size-limit',
    label: 'Staging size limit',
    hint: 'Kubernetes size >= 64Mi (default 10Gi)',
    example: '20Gi',
  },
  { key: 'failure-webhook', label: 'Failure webhook', hint: 'https:// URL or off', example: 'off' },
  { key: 'deadline', label: 'Backup job deadline', hint: 'Duration (e.g. 2h, 90m)', example: '2h' },
  {
    key: 'check-deadline',
    label: 'Check job deadline',
    hint: 'Duration (e.g. 30m)',
    example: '30m',
  },
  {
    key: 'cluster-name',
    label: 'Cluster label',
    hint: 'Hostname tag in restic',
    example: 'prod-eu',
  },
];

export function formatBytes(bytes: number | null | undefined): string {
  if (bytes === null || bytes === undefined || !Number.isFinite(bytes)) return '—';
  if (bytes < 1024) return `${bytes} B`;
  const units = ['KiB', 'MiB', 'GiB', 'TiB'];
  let val = bytes / 1024;
  let idx = 0;
  while (val >= 1024 && idx < units.length - 1) {
    val /= 1024;
    idx += 1;
  }
  return `${val >= 10 ? val.toFixed(0) : val.toFixed(1)} ${units[idx]}`;
}

export function jobOutcomeTone(outcome: BackupJobOutcomeKind): 'ok' | 'warn' | 'err' | 'neutral' {
  if (outcome === 'succeeded') return 'ok';
  if (outcome === 'running' || outcome === 'pending_unschedulable' || outcome === 'retrying') {
    return 'warn';
  }
  if (outcome === 'failed') return 'err';
  return 'neutral';
}

export function originLabel(origin: SnapshotOriginKind): string {
  if (origin === 'this_cluster') return 'This cluster';
  if (origin === 'other_cluster') return 'Other cluster';
  return 'Legacy / untagged';
}

export function originTone(origin: SnapshotOriginKind): 'ok' | 'neutral' | 'warn' {
  if (origin === 'this_cluster') return 'ok';
  if (origin === 'other_cluster') return 'neutral';
  return 'warn';
}

export function repoSourceLabel(source: BackupRepoSource): string {
  if (source.kind === 'cluster') return 'Cluster repository';
  if (source.kind === 'local') return 'Local directory';
  return source.repo;
}

export function describeNoBackupEnable(why: NoBackupEnable): string {
  switch (why.why) {
    case 'dr_confirmation_required':
      return 'You must explicitly confirm that your restic passphrase is saved off-cluster before enabling backups.';
    case 'platform_stack_missing':
      return 'PlatformStack apprafter-system/default was not found on this target.';
    case 'credential_missing':
    case 'invalid_input':
    case 'repo_unreachable':
      return why.detail;
  }
}

export function describeEnableOutcome(out: BackupEnableExecuted): OutcomeMessage {
  switch (out.outcome) {
    case 'enabled':
      return {
        tone: 'ok',
        title: 'Scheduled backups enabled',
        detail: [
          `Repository ${out.bucket} with credential Secret ${out.credentialSecret}.`,
          out.initialJobName !== null ? `Started initial job ${out.initialJobName}.` : null,
          out.initialBackupNote,
        ]
          .filter(Boolean)
          .join(' '),
      };
    case 'refused':
      return {
        tone: 'err',
        title: 'Backup configuration refused',
        detail: `Cluster rejected the patch (${out.kind}).`,
      };
    case 'cert_unavailable':
      return {
        tone: 'err',
        title: 'SealedSecrets controller key unavailable',
        detail: out.detail,
      };
    case 'time_zone_pruned_by_cluster':
      return {
        tone: 'warn',
        title: 'Cluster CRD pruned timeZone',
        detail: `Requested ${out.expected}, but cluster stored ${out.stored ?? 'none'}. Update platform-stack CRD before relying on schedule timezones.`,
      };
    case 'unknown':
      return {
        tone: 'warn',
        title: 'Backup enable outcome unknown',
        detail: 'Check cluster status to confirm PlatformStack reconciliation.',
      };
  }
}

export function describeNoBackupDisable(why: NoBackupDisable): string {
  switch (why.why) {
    case 'platform_stack_missing':
      return 'PlatformStack apprafter-system/default was not found.';
    case 'not_configured':
      return 'No backup bucket is configured on this target.';
    case 'already_disabled':
      return 'Scheduled backups are already disabled.';
  }
}

export function describeDisableOutcome(out: BackupDisableExecuted): OutcomeMessage {
  if (out.outcome === 'disabled') {
    return {
      tone: 'ok',
      title: 'Scheduled backups disabled',
      detail: 'Future scheduled runs are paused; existing snapshots remain intact.',
    };
  }
  if (out.outcome === 'refused') {
    return {
      tone: 'err',
      title: 'Disable refused',
      detail: `Cluster rejected the patch (${out.kind}).`,
    };
  }
  return {
    tone: 'warn',
    title: 'Disable outcome unknown',
    detail: 'Refresh status to check PlatformStack.',
  };
}

export function describeNoBackupSet(why: NoBackupSet): string {
  switch (why.why) {
    case 'platform_stack_missing':
      return 'PlatformStack apprafter-system/default was not found.';
    case 'not_configured':
      return 'Configure backups before editing individual settings.';
    case 'invalid_input':
      return why.detail;
  }
}

export function describeSetOutcome(out: BackupSetExecuted): OutcomeMessage {
  switch (out.outcome) {
    case 'updated':
      return {
        tone: 'ok',
        title: `Updated ${out.key}`,
        detail: `Set ${out.key} = ${out.value}.`,
      };
    case 'pruned_by_cluster':
      return {
        tone: 'warn',
        title: `Field ${out.key} pruned by cluster`,
        detail: out.detail,
      };
    case 'refused':
      return {
        tone: 'err',
        title: 'Setting rejected',
        detail: `Cluster rejected patch (${out.kind}).`,
      };
    case 'unknown':
      return {
        tone: 'warn',
        title: 'Update outcome unknown',
        detail: 'Refresh backup status to confirm.',
      };
  }
}

export function describeNoBackupRun(why: NoBackupRun): string {
  switch (why.why) {
    case 'cron_job_missing':
      return 'CronJob apprafter-system/apprafter-backup was not found on this target.';
    case 'job_already_active':
      return `Backup job ${why.job} is already running.`;
    case 'invalid_cron_job_template':
      return why.detail;
  }
}

export function describeRunOutcome(out: BackupRunExecuted): OutcomeMessage {
  switch (out.outcome) {
    case 'triggered':
      return {
        tone: out.succeeded === false ? 'err' : 'ok',
        title: `Manual backup job ${out.jobName}`,
        detail: out.detail ?? (out.waited ? 'Finished.' : 'Dispatched in cluster.'),
      };
    case 'job_already_active':
      return {
        tone: 'warn',
        title: 'Backup job already active',
        detail: `Active job ${out.job} prevented duplicate start.`,
      };
    case 'refused':
      return {
        tone: 'err',
        title: 'Manual backup refused',
        detail: `Cluster rejected Job creation (${out.kind}).`,
      };
    case 'unknown':
      return {
        tone: 'warn',
        title: 'Run outcome unknown',
        detail: 'Check cluster Jobs in apprafter-system.',
      };
  }
}

export function describeNoBackupCreate(why: NoBackupCreate): string {
  switch (why.why) {
    case 'no_applications':
      return 'No matching Application namespaces were found to back up.';
    case 'passphrase_required':
      return 'A restic passphrase is required to write to the repository.';
    case 'invalid_input':
      return why.detail;
  }
}

export function describeCreateOutcome(out: BackupCreateExecuted): OutcomeMessage {
  const warn =
    out.uncapturedWarnings.length > 0 ? ` Warnings: ${out.uncapturedWarnings.join('; ')}` : '';
  return {
    tone: out.uncapturedWarnings.length > 0 ? 'warn' : 'ok',
    title: 'On-demand snapshot created',
    detail: `Snapshot ${out.snapshotId ?? '(recorded)'} pushed to ${out.repo} (${out.namespaces.join(', ')}).${warn}`,
  };
}

export function describeNoBackupExport(why: NoBackupExport): string {
  switch (why.why) {
    case 'no_applications':
      return 'No matching Application namespaces were found to export.';
    case 'invalid_out_dir':
      return why.detail;
  }
}

export function describeExportOutcome(out: BackupExportExecuted): OutcomeMessage {
  const warn =
    out.uncapturedWarnings.length > 0 ? ` Warnings: ${out.uncapturedWarnings.join('; ')}` : '';
  return {
    tone: out.uncapturedWarnings.length > 0 ? 'warn' : 'ok',
    title: 'Unencrypted export complete',
    detail: `Wrote ${out.namespaces.length} namespace(s), ${out.claimCount} claim(s) (${out.extractedCount} data dump(s)) to ${out.outDir}.${warn}`,
  };
}

export function describeNoMaintenance(why: NoBackupMaintenance): string {
  return why.detail;
}

export function describeCheckOutcome(out: BackupCheckExecuted): OutcomeMessage {
  const stats = [
    out.snapshotsCount !== null ? `${out.snapshotsCount} snapshot(s)` : null,
    out.totalSizeBytes !== null ? formatBytes(out.totalSizeBytes) : null,
  ]
    .filter(Boolean)
    .join(', ');
  return {
    tone: 'ok',
    title: out.readData ? 'Full repository check passed' : 'Repository index check passed',
    detail: `${out.repo}${stats !== '' ? ` (${stats})` : ''}.`,
  };
}

export function describeUnlockOutcome(out: BackupUnlockExecuted): OutcomeMessage {
  return {
    tone: 'ok',
    title: 'Stale locks removed',
    detail: `Unlocked restic repository ${out.repo}.`,
  };
}

export function describeNoBackupPrune(why: NoBackupPrune): string {
  switch (why.why) {
    case 'invalid_input':
    case 'repo_or_creds_missing':
    case 'offline_cluster_uid_mismatch':
      return why.detail;
  }
}

export function describePruneOutcome(out: BackupPruneExecuted): OutcomeMessage {
  switch (out.outcome) {
    case 'pruned':
      return {
        tone: 'ok',
        title: `Pruned ${out.forgotRuns} old run(s)`,
        detail: `Forgot ${out.forgotSnapshots} snapshot(s), kept ${out.keptRuns} run(s) in ${out.repo}.`,
      };
    case 'nothing_to_prune':
      return {
        tone: 'info',
        title: 'Nothing to prune',
        detail: `All ${out.keptRuns} run(s) remain within the retention policy.`,
      };
    case 'not_permitted':
      return {
        tone: 'err',
        title: 'Prune blocked by policy',
        detail: out.detail,
      };
    case 'stamp_refused':
      return {
        tone: 'warn',
        title: 'Prune finished, cluster timestamp refused',
        detail: `Forgot ${out.forgotSnapshots} snapshot(s), but annotation patch returned ${out.kind}.`,
      };
  }
}

export function describeNoBackupRestore(why: NoBackupRestore): string {
  switch (why.why) {
    case 'conflicting_modes':
      return 'Data-only restore and reprovision cannot be combined.';
    case 'reprovision_deferred':
      return 'Full VM reprovisioning during restore is deferred in AppRafter Desktop; use Into-Running cluster restore or `apprafter restore --reprovision` from CLI.';
    case 'reprovision_refused':
      return why.detail;
    case 'repo_or_creds_missing':
      return why.detail;
    case 'schedule_choice_required':
      return 'Full cluster restore requires selecting whether to keep or discard the source backup schedule.';
  }
}

export function describeRestoreOutcome(out: BackupRestoreExecuted): OutcomeMessage {
  const warn = out.warnings.length > 0 ? ` Warnings: ${out.warnings.join('; ')}` : '';
  return {
    tone: out.warnings.length > 0 ? 'warn' : 'ok',
    title: out.dataOnly ? 'Data-only restore completed' : 'Cluster restore completed',
    detail: `Snapshot ${out.snapshotId} -> ${out.namespaces.join(', ') || 'cluster'}, ${out.appsResumed} app(s) resumed. ${out.scheduleNote}${warn}`,
  };
}
