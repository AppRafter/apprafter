// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Backups screen (`backup status/list/show/enable/disable/set/run/create/prune/check/unlock`,
// `export`, `restore` — D.11 / WI-1207).
import {
  type ReactNode,
  useCallback,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
} from 'react';
import { AlertCallout } from '../../components/AlertCallout';
import { Button } from '../../components/Button';
import { Card } from '../../components/Card';
import { type DataColumn, DataTable, type SortState, sortRows } from '../../components/DataTable';
import {
  ArchiveIcon,
  ArrowsClockwiseIcon,
  CheckCircleIcon,
  ClockCounterClockwiseIcon,
  HardDriveIcon,
  LockSimpleIcon,
  PencilSimpleIcon,
  PlusIcon,
  ShieldIcon,
  SlidersHorizontalIcon,
  SpinnerGapIcon,
  TrashIcon,
  WarningCircleIcon,
} from '../../components/icons';
import { PageHeader } from '../../components/PageHeader';
import { CardRow } from '../../components/SettingRow';
import { StatePanel } from '../../components/StatePanel';
import { StatusPill } from '../../components/StatusPill';
import { Tabs } from '../../components/Tabs';
import { TextField } from '../../components/TextField';
import type { BackupCredsParam } from '../../ipc/api';
import * as api from '../../ipc/api';
import type { BackupCheckForm } from '../../ipc/generated/BackupCheckForm';
import type { BackupCreateForm } from '../../ipc/generated/BackupCreateForm';
import type { BackupDisableForm } from '../../ipc/generated/BackupDisableForm';
import type { BackupEnableForm } from '../../ipc/generated/BackupEnableForm';
import type { BackupExportForm } from '../../ipc/generated/BackupExportForm';
import type { BackupListForm } from '../../ipc/generated/BackupListForm';
import type { BackupListReport } from '../../ipc/generated/BackupListReport';
import type { BackupPruneForm } from '../../ipc/generated/BackupPruneForm';
import type { BackupRepoSource } from '../../ipc/generated/BackupRepoSource';
import type { BackupRestoreForm } from '../../ipc/generated/BackupRestoreForm';
import type { BackupRunForm } from '../../ipc/generated/BackupRunForm';
import type { BackupSetForm } from '../../ipc/generated/BackupSetForm';
import type { BackupShowForm } from '../../ipc/generated/BackupShowForm';
import type { BackupSnapshotRow } from '../../ipc/generated/BackupSnapshotRow';
import type { BackupStatusReport } from '../../ipc/generated/BackupStatusReport';
import type { BackupUnlockForm } from '../../ipc/generated/BackupUnlockForm';
import type { LiveRead } from '../../ipc/generated/LiveRead';
import type { OpId } from '../../ipc/generated/OpId';
import type { ReadId } from '../../ipc/generated/ReadId';
import { operationsSnapshot, watchOperations } from '../../ipc/operations';
import { sectionInfo } from '../../shell/sections';
import { useBackupStatusRead } from '../../state/backups';
import { useRead } from '../../state/read';
import { useScope } from '../../state/scope';
import { formatLocalTimestamp } from '../../state/timestamps';
import {
  DataReadGate,
  dataReadView,
  useDataReadChrome,
  useDataSectionFacts,
} from '../data/dataReadChrome';
import type { ReadTabPreviewOwner } from '../readTab/ReadTabPreview';
import {
  BackupCheckModal,
  BackupCreateModal,
  BackupExportModal,
  BackupPruneModal,
  BackupRestoreModal,
  BackupRunModal,
  BackupSetModal,
  BackupUnlockModal,
  type CredsDraft,
  CredsFields,
  DisableBackupModal,
  EMPTY_CREDS,
  EnableBackupModal,
  SnapshotDetailModal,
  toCredsInput,
} from './BackupsModals';
import {
  formatBytes,
  jobOutcomeTone,
  type OutcomeMessage,
  originLabel,
  originTone,
} from './backupCopy';

type SubTab = 'overview' | 'snapshots' | 'maintenance';
type SourceKind = 'cluster' | 'local' | 'custom';

type ActiveModal =
  | { readonly kind: 'enable' }
  | { readonly kind: 'disable' }
  | { readonly kind: 'set' }
  | { readonly kind: 'run' }
  | { readonly kind: 'create' }
  | { readonly kind: 'export' }
  | { readonly kind: 'check' }
  | { readonly kind: 'unlock' }
  | { readonly kind: 'prune' }
  | { readonly kind: 'restore'; readonly snapshot: string | null }
  | { readonly kind: 'show'; readonly snapshotId: string }
  | null;

export interface BackupsScreenHostProps {
  readonly owner: ReadTabPreviewOwner;
  readonly live: boolean;
  readonly onLiveChange: (live: boolean) => void;
  readonly onOpenTarget: () => void;
  readonly onSecurity: () => void;
  readonly blocked: boolean;
  readonly readStatus?: (target: string, readId: ReadId) => Promise<LiveRead<BackupStatusReport>>;
  readonly prepareList?:
    | ((args: BackupListForm, creds?: BackupCredsParam | null) => Promise<OpId>)
    | undefined;
  readonly prepareShow?:
    | ((args: BackupShowForm, creds?: BackupCredsParam | null) => Promise<OpId>)
    | undefined;
  readonly prepareEnable?:
    | ((args: BackupEnableForm, creds?: BackupCredsParam | null) => Promise<OpId>)
    | undefined;
  readonly prepareDisable?: ((args: BackupDisableForm) => Promise<OpId>) | undefined;
  readonly prepareSet?: ((args: BackupSetForm) => Promise<OpId>) | undefined;
  readonly prepareRun?: ((args: BackupRunForm) => Promise<OpId>) | undefined;
  readonly prepareCreate?:
    | ((args: BackupCreateForm, creds?: BackupCredsParam | null) => Promise<OpId>)
    | undefined;
  readonly prepareExport?: ((args: BackupExportForm) => Promise<OpId>) | undefined;
  readonly prepareCheck?:
    | ((args: BackupCheckForm, creds?: BackupCredsParam | null) => Promise<OpId>)
    | undefined;
  readonly prepareUnlock?:
    | ((args: BackupUnlockForm, creds?: BackupCredsParam | null) => Promise<OpId>)
    | undefined;
  readonly preparePrune?:
    | ((args: BackupPruneForm, creds?: BackupCredsParam | null) => Promise<OpId>)
    | undefined;
  readonly prepareRestore?:
    | ((args: BackupRestoreForm, creds?: BackupCredsParam | null) => Promise<OpId>)
    | undefined;
}

function buildSource(kind: SourceKind, customRepo: string): BackupRepoSource {
  if (kind === 'local') return { kind: 'local' };
  if (kind === 'custom') return { kind: 'custom', repo: customRepo.trim() };
  return { kind: 'cluster' };
}

export function BackupsScreenHost({
  owner,
  live,
  onLiveChange,
  onOpenTarget,
  onSecurity,
  blocked,
  readStatus = api.backupStatus,
  prepareList = api.opStartBackupList,
  prepareShow = api.opStartBackupShow,
  prepareEnable = api.opStartBackupEnablePrepare,
  prepareDisable = api.opStartBackupDisablePrepare,
  prepareSet = api.opStartBackupSetPrepare,
  prepareRun = api.opStartBackupRunPrepare,
  prepareCreate = api.opStartBackupCreatePrepare,
  prepareExport = api.opStartBackupExportPrepare,
  prepareCheck = api.opStartBackupCheckPrepare,
  prepareUnlock = api.opStartBackupUnlockPrepare,
  preparePrune = api.opStartBackupPrunePrepare,
  prepareRestore = api.opStartBackupRestorePrepare,
}: BackupsScreenHostProps): ReactNode {
  const facts = useDataSectionFacts({
    owner,
    live,
    onLiveChange,
    onOpenTarget,
    onSecurity,
    blocked,
  });
  const scope = useScope();
  const [subtab, setSubtab] = useState<SubTab>('overview');
  const [modal, setModal] = useState<ActiveModal>(null);
  const [notice, setNotice] = useState<OutcomeMessage | null>(null);
  const [sourceKind, setSourceKind] = useState<SourceKind>('cluster');
  const [customRepo, setCustomRepo] = useState('');
  const [allClusters, setAllClusters] = useState(false);
  const [details, setDetails] = useState(false);
  const [listCreds, setListCreds] = useState<CredsDraft>(EMPTY_CREDS);
  const [credsOpen, setCredsOpen] = useState(false);
  const [listReport, setListReport] = useState<BackupListReport | null>(null);
  const [listError, setListError] = useState<string | null>(null);
  const [listing, setListing] = useState(false);
  const [sort, setSort] = useState<SortState>({ column: 'time', direction: 'descending' });
  const listRead = useRead<BackupListReport>();
  const runningListOpId = listRead.state.status === 'running' ? listRead.state.opId : null;
  const listOpView = useSyncExternalStore(watchOperations, () =>
    runningListOpId !== null ? operationsSnapshot().get(runningListOpId) : undefined,
  );
  const listStageTitle = listOpView?.stage?.title ?? 'Loading snapshots from repository…';
  const listProgressText = useMemo(() => {
    const prog = listOpView?.progress;
    if (prog !== null && prog !== undefined) {
      return prog.total !== null
        ? `${prog.done} / ${prog.total} ${prog.unit}`
        : `${prog.done} ${prog.unit}`;
    }
    return details
      ? 'Fetching snapshot list and manifest summaries from the repository…'
      : 'Fetching snapshot list from the repository…';
  }, [details, listOpView?.progress]);
  const alive = useRef(true);
  const allClustersId = useId();
  const detailsId = useId();

  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  const statusQuery = useBackupStatusRead({
    target: facts.target,
    nextReadId: facts.owner.nextReadId,
    onCancelError: facts.owner.onCancelError,
    refresh: facts.refresh,
    live: facts.live,
    visibility: facts.visibility,
    pauseHidden: facts.pauseHidden,
    readStatus,
  });

  useEffect(() => {
    if (!alive.current || scope.gone()) return;
    if (listRead.state.status === 'failed') {
      setListError(listRead.state.error.message);
    } else if (listRead.state.status === 'cancelled') {
      setListError('Snapshot listing cancelled.');
    }
  }, [listRead.state, scope]);

  const activeSource = useMemo(() => buildSource(sourceKind, customRepo), [sourceKind, customRepo]);

  const runList = useCallback(async () => {
    if (listing) return;
    setListError(null);
    setListing(true);
    const result = await listRead.run(() =>
      prepareList(
        {
          target: facts.target,
          source: activeSource,
          details,
          allClusters,
        },
        toCredsInput(listCreds),
      ),
    );
    setListing(false);
    if (!alive.current || scope.gone()) return;
    if (result !== null) setListReport(result);
  }, [
    activeSource,
    allClusters,
    details,
    facts.target,
    listCreds,
    listRead,
    listing,
    prepareList,
    scope,
  ]);

  const handleMutationDone = useCallback(
    (msg: OutcomeMessage) => {
      setNotice(msg);
      void statusQuery.refetch();
      if (subtab === 'snapshots' || listReport !== null) {
        void runList();
      }
    },
    [listReport, runList, statusQuery, subtab],
  );

  const statusView = dataReadView(statusQuery, facts.owner);
  const report =
    statusView.status === 'ready' && statusView.value.reach.status === 'reached'
      ? statusView.value.report
      : null;

  const headerActions = (
    <>
      <Button icon={PlusIcon} onClick={() => facts.runCommand(() => setModal({ kind: 'create' }))}>
        Create snapshot
      </Button>
      <Button
        variant="primary"
        icon={ShieldIcon}
        onClick={() => facts.runCommand(() => setModal({ kind: 'enable' }))}
      >
        {report?.configured ? 'Reconfigure' : 'Enable backups'}
      </Button>
    </>
  );
  const chrome = useDataReadChrome(statusQuery, facts, headerActions);

  const snapshotColumns = useMemo<readonly DataColumn<BackupSnapshotRow>[]>(
    () => [
      {
        id: 'shortId',
        header: 'Snapshot',
        width: '175px',
        sortValue: (r) => r.shortId,
        title: (r) => r.id,
        cell: (r) => (
          <div className="bak-snapshot-cell">
            <span className="data-cell-mono" title={r.id}>
              {r.shortId}
            </span>
            {!r.complete ? (
              <StatusPill tone="warn" dot>
                Incomplete · {r.partCount} {r.partCount === 1 ? 'part' : 'parts'}
              </StatusPill>
            ) : r.stagingMode === 'sequential' ? (
              <span className="bak-run-meta">
                sequential · {r.partCount} {r.partCount === 1 ? 'part' : 'parts'}
              </span>
            ) : null}
          </div>
        ),
      },
      {
        id: 'time',
        header: 'Created',
        width: '185px',
        sortValue: (r) => formatLocalTimestamp(r.time)?.epochMs ?? null,
        title: (r) => formatLocalTimestamp(r.time)?.title ?? r.time,
        cell: (r) => {
          const ts = formatLocalTimestamp(r.time);
          return (
            <span className="data-timestamp-main" title={ts?.title ?? r.time}>
              {ts?.display ?? r.time}
            </span>
          );
        },
      },
      {
        id: 'origin',
        header: 'Origin',
        width: '140px',
        sortValue: (r) => r.origin,
        cell: (r) => (
          <StatusPill tone={originTone(r.origin)} dot>
            {originLabel(r.origin)}
          </StatusPill>
        ),
      },
      {
        id: 'hostname',
        header: 'Host',
        width: '130px',
        sortValue: (r) => r.hostname,
        title: (r) => (r.clusterUid !== null ? `${r.hostname} (${r.clusterUid})` : r.hostname),
        cell: (r) => (
          <span className="data-cell-truncate" title={r.hostname}>
            {r.hostname}
          </span>
        ),
      },
      {
        id: 'summary',
        header: 'Manifest',
        sortValue: (r) => r.details?.namespaces.join(', ') ?? '',
        title: (r) => r.details?.namespaces.join(', '),
        cell: (r) => {
          if (!r.complete) {
            return (
              <span className="net-card-sub">
                Incomplete run — no manifest.json (cannot restore)
              </span>
            );
          }
          if (r.details === null) {
            return <span className="net-card-sub">Manifest not loaded (click row to inspect)</span>;
          }
          return (
            <div className="data-chips">
              {r.details.namespaces.map((ns) => (
                <span key={ns} className="chip" title={ns}>
                  <span className="data-chip-text">{ns}</span>
                </span>
              ))}
              <span className="net-card-sub">
                {r.details.appCount} app(s) · {r.details.claimCount} claim(s)
              </span>
            </div>
          );
        },
      },
      {
        id: 'actions',
        header: 'Actions',
        headerHidden: true,
        align: 'end',
        width: '112px',
        cell: (r) => (
          <div className="data-row-actions">
            <Button
              size={26}
              variant="danger"
              disabled={!r.complete}
              title={
                r.complete
                  ? undefined
                  : 'Incomplete sequential run has no manifest.json and cannot be restored'
              }
              onClick={(e) => {
                e.stopPropagation();
                if (!r.complete) return;
                facts.runCommand(() => setModal({ kind: 'restore', snapshot: r.id }));
              }}
            >
              Restore
            </Button>
          </div>
        ),
      },
    ],
    [facts],
  );

  const sortedSnapshots = useMemo(
    () => sortRows(listReport?.snapshots ?? [], snapshotColumns, sort),
    [listReport?.snapshots, snapshotColumns, sort],
  );

  const info = sectionInfo('backups');
  const pageTitle = (
    <PageHeader
      title={info.label}
      size={22}
      sub={info.sub?.(facts.target)}
      actions={chrome.controls}
    />
  );

  const tabItems = useMemo(
    () => [
      { id: 'overview' as const, label: 'Schedule & Status', icon: ArchiveIcon },
      {
        id: 'snapshots' as const,
        label: 'Snapshots',
        icon: ClockCounterClockwiseIcon,
        ...(listReport !== null ? { count: listReport.snapshots.length } : {}),
      },
      { id: 'maintenance' as const, label: 'Maintenance & Restore', icon: HardDriveIcon },
    ],
    [listReport],
  );

  const renderModals = () => {
    if (modal === null) return null;
    if (modal.kind === 'enable') {
      return (
        <EnableBackupModal
          target={facts.target}
          initialConfig={report?.config ?? null}
          prepare={prepareEnable}
          onDone={handleMutationDone}
          onClose={() => setModal(null)}
        />
      );
    }
    if (modal.kind === 'disable') {
      return (
        <DisableBackupModal
          target={facts.target}
          prepare={prepareDisable}
          onDone={handleMutationDone}
          onClose={() => setModal(null)}
        />
      );
    }
    if (modal.kind === 'set') {
      return (
        <BackupSetModal
          target={facts.target}
          initialConfig={report?.config ?? null}
          enabled={report?.enabled}
          prepare={prepareSet}
          onDone={handleMutationDone}
          onClose={() => setModal(null)}
        />
      );
    }
    if (modal.kind === 'run') {
      return (
        <BackupRunModal
          target={facts.target}
          prepare={prepareRun}
          onDone={handleMutationDone}
          onClose={() => setModal(null)}
        />
      );
    }
    if (modal.kind === 'create') {
      return (
        <BackupCreateModal
          target={facts.target}
          prepare={prepareCreate}
          onDone={handleMutationDone}
          onClose={() => setModal(null)}
        />
      );
    }
    if (modal.kind === 'export') {
      return (
        <BackupExportModal
          target={facts.target}
          prepare={prepareExport}
          onDone={handleMutationDone}
          onClose={() => setModal(null)}
        />
      );
    }
    if (modal.kind === 'check') {
      return (
        <BackupCheckModal
          target={facts.target}
          source={activeSource}
          prepare={prepareCheck}
          onDone={handleMutationDone}
          onClose={() => setModal(null)}
        />
      );
    }
    if (modal.kind === 'unlock') {
      return (
        <BackupUnlockModal
          target={facts.target}
          source={activeSource}
          prepare={prepareUnlock}
          onDone={handleMutationDone}
          onClose={() => setModal(null)}
        />
      );
    }
    if (modal.kind === 'prune') {
      return (
        <BackupPruneModal
          target={facts.target}
          source={activeSource}
          initialConfig={report?.config ?? null}
          prepare={preparePrune}
          onDone={handleMutationDone}
          onClose={() => setModal(null)}
        />
      );
    }
    if (modal.kind === 'restore') {
      return (
        <BackupRestoreModal
          target={facts.target}
          source={activeSource}
          initialSnapshot={modal.snapshot}
          availableSnapshots={listReport?.snapshots.filter((s) => s.complete) ?? []}
          prepare={prepareRestore}
          onDone={handleMutationDone}
          onClose={() => setModal(null)}
        />
      );
    }
    return (
      <SnapshotDetailModal
        target={facts.target}
        source={activeSource}
        snapshotId={modal.snapshotId}
        creds={listCreds}
        prepareShow={prepareShow}
        onRestore={(snapId) => setModal({ kind: 'restore', snapshot: snapId })}
        onClose={() => setModal(null)}
      />
    );
  };

  const repoSourceControls = (
    <>
      <div className="data-segment">
        <span className="bak-kv-label">Repository source</span>
        <div className="data-segment-row">
          {(['cluster', 'local', 'custom'] as const).map((kind) => (
            <Button
              key={kind}
              size={26}
              variant={sourceKind === kind ? 'primary' : 'secondary'}
              onClick={() => setSourceKind(kind)}
            >
              {kind === 'cluster'
                ? 'Cluster S3'
                : kind === 'local'
                  ? 'Local backups'
                  : 'Custom repo'}
            </Button>
          ))}
        </div>
      </div>
      {sourceKind === 'custom' && (
        <div className="bak-source-custom">
          <TextField
            label="Repository URL or path"
            value={customRepo}
            onChange={setCustomRepo}
            placeholder="s3:https://... or /path/to/repo"
          />
        </div>
      )}
    </>
  );

  return (
    <div className="page bak-page">
      {pageTitle}
      {notice !== null && (
        <AlertCallout tone={notice.tone} icon={CheckCircleIcon} title={notice.title}>
          {notice.detail}
        </AlertCallout>
      )}
      <Tabs
        value={subtab}
        items={tabItems}
        onChange={(next) => {
          setSubtab(next);
          if (next === 'snapshots' && listReport === null && report?.configured) {
            void runList();
          }
        }}
        ariaLabel="Backups sections"
      />
      {subtab === 'maintenance' ? (
        <>
          <div className="bak-source-bar">{repoSourceControls}</div>
          <div className="bak-maint-grid">
            <div className="net-card">
              <div className="net-card-head">
                <span className="net-card-title">Repository integrity</span>
              </div>
              <p className="net-card-sub">
                Verify restic index, snapshots, and optionally read all packed data blobs.
              </p>
              <div className="bak-actions-bar">
                <Button
                  icon={CheckCircleIcon}
                  onClick={() => facts.runCommand(() => setModal({ kind: 'check' }))}
                >
                  Verify repository
                </Button>
              </div>
            </div>

            <div className="net-card">
              <div className="net-card-head">
                <span className="net-card-title">Stale locks</span>
              </div>
              <p className="net-card-sub">
                Remove stale restic lock files left behind by interrupted backups or restores.
              </p>
              <div className="bak-actions-bar">
                <Button
                  icon={LockSimpleIcon}
                  onClick={() => facts.runCommand(() => setModal({ kind: 'unlock' }))}
                >
                  Remove stale locks
                </Button>
              </div>
            </div>

            <div className="net-card">
              <div className="net-card-head">
                <span className="net-card-title">Retention prune</span>
              </div>
              <p className="net-card-sub">
                Permanently forget and repack snapshots outside daily/weekly/monthly retention
                buckets.
              </p>
              <div className="bak-actions-bar">
                <Button
                  variant="danger"
                  icon={TrashIcon}
                  onClick={() => facts.runCommand(() => setModal({ kind: 'prune' }))}
                >
                  Prune snapshots
                </Button>
              </div>
            </div>

            <div className="net-card">
              <div className="net-card-head">
                <span className="net-card-title">Cluster &amp; Data Restore</span>
              </div>
              <p className="net-card-sub">
                Replay a complete backup snapshot, claim-only data, or reprovision a fresh target
                from backup.
              </p>
              <div className="bak-actions-bar">
                <Button
                  variant="danger"
                  icon={ClockCounterClockwiseIcon}
                  onClick={() =>
                    facts.runCommand(() => setModal({ kind: 'restore', snapshot: null }))
                  }
                >
                  Restore from backup
                </Button>
              </div>
            </div>
          </div>
        </>
      ) : (
        <DataReadGate
          read={statusView}
          target={facts.target}
          lastContact={facts.lastContact}
          now={facts.now}
          actions={chrome.actions}
          loadingTitle="Loading backup status…"
        >
          {(reached) => {
            const cfg = reached.config;
            const runner = reached.runnerStatus;
            if (subtab === 'overview') {
              const lastCheckTs = formatLocalTimestamp(
                runner?.lastCheck ?? reached.lastCheckJob?.completionTime,
              );
              const repoStatsTs = formatLocalTimestamp(runner?.repoStatsAt);
              const lastFailureTs = formatLocalTimestamp(runner?.lastFailure);
              const backupErrorVisible =
                runner?.lastError != null &&
                runner.lastError.trim() !== '' &&
                (reached.lastBackupJob?.outcome === 'failed' ||
                  (runner.lastFailure != null &&
                    (runner.lastSuccess == null || runner.lastFailure > runner.lastSuccess)));
              const checkFailed =
                (runner?.lastCheckError != null && runner.lastCheckError.trim() !== '') ||
                reached.lastCheckJob?.outcome === 'failed' ||
                runner?.lastCheckResult === 'failed';
              const unhealthy =
                reached.healthyCondition !== null && reached.healthyCondition.status !== 'True';
              return (
                <>
                  {!reached.configured && (
                    <StatePanel
                      title="Scheduled backups are not configured"
                      text="Configure an S3 bucket and restic passphrase to turn on automatic off-site snapshots, or create an on-demand local backup or plaintext export."
                      actions={
                        <Button
                          variant="primary"
                          onClick={() => facts.runCommand(() => setModal({ kind: 'enable' }))}
                        >
                          Enable scheduled backups
                        </Button>
                      }
                    />
                  )}
                  {(unhealthy || backupErrorVisible || checkFailed) && (
                    <div className="bak-alerts-stack">
                      {unhealthy && reached.healthyCondition !== null && (
                        <AlertCallout
                          tone={reached.healthyCondition.status === 'False' ? 'err' : 'warn'}
                          icon={WarningCircleIcon}
                          title={
                            reached.healthyCondition.status === 'False'
                              ? 'Backups are unhealthy'
                              : 'Backup health is unknown'
                          }
                        >
                          {reached.healthyCondition.message ??
                            reached.healthyCondition.reason ??
                            'BackupHealthy condition is not True.'}
                        </AlertCallout>
                      )}
                      {backupErrorVisible && (
                        <AlertCallout
                          tone="err"
                          icon={WarningCircleIcon}
                          title="Last scheduled backup failed"
                        >
                          {runner?.lastError}
                        </AlertCallout>
                      )}
                      {checkFailed && (
                        <AlertCallout
                          tone="err"
                          icon={WarningCircleIcon}
                          title="Last repository verification failed"
                        >
                          {runner?.lastCheckError ??
                            reached.lastCheckJob?.detail ??
                            'The scheduled check job failed.'}
                        </AlertCallout>
                      )}
                    </div>
                  )}
                  {reached.configured && cfg !== null && (
                    <>
                      <div className="bak-kpi-strip">
                        <div className="bak-kpi">
                          <div className="bak-kpi-head">
                            <span className="bak-kpi-label">Schedule</span>
                            <StatusPill tone={reached.enabled ? 'ok' : 'warn'} dot>
                              {reached.enabled ? 'Enabled' : 'Disabled'}
                            </StatusPill>
                          </div>
                          <div className="bak-kpi-value" title={cfg.schedule ?? undefined}>
                            {cfg.scheduleHuman ?? cfg.schedule ?? '—'}
                          </div>
                          <div className="bak-kpi-sub">
                            Verify: {cfg.checkScheduleHuman ?? cfg.checkSchedule ?? '—'}
                          </div>
                        </div>

                        <div className="bak-kpi">
                          <div className="bak-kpi-head">
                            <span className="bak-kpi-label">Last backup</span>
                            {reached.lastBackupJob !== null && (
                              <StatusPill tone={jobOutcomeTone(reached.lastBackupJob.outcome)} dot>
                                {reached.lastBackupJob.outcome}
                              </StatusPill>
                            )}
                          </div>
                          <div
                            className="bak-kpi-value"
                            title={
                              formatLocalTimestamp(reached.lastBackupJob?.completionTime)?.title
                            }
                          >
                            {formatLocalTimestamp(reached.lastBackupJob?.completionTime)?.display ??
                              (reached.lastBackupJob !== null ? 'Recorded' : 'None')}
                          </div>
                          <div className="bak-kpi-sub" title={lastCheckTs?.title}>
                            {reached.lastCheckJob !== null
                              ? `Last verify: ${reached.lastCheckJob.outcome}${lastCheckTs !== null ? ` · ${lastCheckTs.display}` : ''}`
                              : lastCheckTs !== null
                                ? `Last verify: ${lastCheckTs.display}`
                                : 'No verify job recorded'}
                          </div>
                        </div>

                        <div className="bak-kpi">
                          <div className="bak-kpi-head">
                            <span className="bak-kpi-label">Repository</span>
                          </div>
                          <div className="bak-kpi-value">{formatBytes(runner?.repoBytes)}</div>
                          <div className="bak-kpi-sub">
                            {runner?.repoSnapshots ?? '—'} snapshots · {runner?.repoBlobs ?? '—'}{' '}
                            blobs
                          </div>
                          {repoStatsTs !== null && (
                            <div
                              className="bak-kpi-sub"
                              title={`Stats refreshed by the scheduled verify job (${repoStatsTs.title})`}
                            >
                              As of {repoStatsTs.display}
                            </div>
                          )}
                        </div>

                        <div className="bak-kpi">
                          <div className="bak-kpi-head">
                            <span className="bak-kpi-label">Retention</span>
                            {reached.retentionCondition?.notEnforcedWarning && (
                              <StatusPill tone="warn">Check-only prune</StatusPill>
                            )}
                          </div>
                          <div className="bak-kpi-value">
                            {cfg.keepDaily ?? '—'}d / {cfg.keepWeekly ?? '—'}w /{' '}
                            {cfg.keepMonthly ?? '—'}m
                          </div>
                          <div className="bak-kpi-sub">Enforce mode: {cfg.enforce ?? 'check'}</div>
                        </div>
                      </div>

                      <div className="bak-overview-grid">
                        <Card title="Schedule & Policy" note={cfg.clusterName ?? facts.target}>
                          <CardRow
                            label="Repository"
                            value={
                              <span className="bak-wrap-mono" title={cfg.bucket ?? undefined}>
                                {cfg.bucket ?? '—'}
                              </span>
                            }
                          />
                          {cfg.schedule !== null && (
                            <CardRow
                              label="Schedule spec"
                              value={<span className="bak-wrap-mono">{cfg.schedule}</span>}
                            />
                          )}
                          <CardRow
                            label="Timezone · Staging"
                            value={`${cfg.timeZone ?? 'UTC'} · ${cfg.stagingMode ?? 'auto'}`}
                          />
                          <CardRow
                            label="Staging size limit"
                            value={
                              <span className="bak-wrap-mono">
                                {cfg.stagingSizeLimit ?? '10Gi (default)'}
                              </span>
                            }
                          />
                          {cfg.credentialSecret !== null && (
                            <CardRow
                              label="Credential Secret"
                              value={
                                <span className="bak-wrap-mono" title={cfg.credentialSecret}>
                                  {cfg.credentialSecret}
                                </span>
                              }
                            />
                          )}
                          {cfg.failureWebhook !== null && (
                            <CardRow
                              label="Failure webhook"
                              value={
                                <span className="bak-wrap-mono" title={cfg.failureWebhook}>
                                  {cfg.failureWebhook}
                                </span>
                              }
                            />
                          )}
                        </Card>

                        <Card title="Jobs & Repository Health">
                          <CardRow
                            label="Last backup job"
                            value={
                              <span
                                className="bak-wrap-mono"
                                title={reached.lastBackupJob?.name ?? undefined}
                              >
                                {reached.lastBackupJob?.name ?? 'None'}
                              </span>
                            }
                          />
                          {lastFailureTs !== null && (
                            <CardRow
                              label="Last failure"
                              value={
                                <span title={lastFailureTs.title}>{lastFailureTs.display}</span>
                              }
                            />
                          )}
                          <CardRow
                            label="Last verify job"
                            value={
                              <span
                                className="bak-wrap-mono"
                                title={reached.lastCheckJob?.name ?? undefined}
                              >
                                {reached.lastCheckJob?.name ?? 'None'}
                              </span>
                            }
                          />
                          <CardRow
                            label="Last verify"
                            value={
                              <span title={lastCheckTs?.title}>
                                {lastCheckTs?.display ?? 'Never'}
                              </span>
                            }
                          />
                          <CardRow
                            label="Active job"
                            value={
                              <span
                                className="bak-wrap-mono"
                                title={reached.activeJobName ?? undefined}
                              >
                                {reached.activeJobName ?? 'Idle'}
                              </span>
                            }
                          />
                          <CardRow
                            label="Last check result"
                            value={runner?.lastCheckResult ?? 'Not recorded'}
                          />
                          <CardRow
                            label="Last prune"
                            value={
                              <span
                                title={
                                  formatLocalTimestamp(
                                    runner?.lastPrune ?? reached.lastExternalPrune,
                                  )?.title
                                }
                              >
                                {formatLocalTimestamp(
                                  runner?.lastPrune ?? reached.lastExternalPrune,
                                )?.display ?? 'Never'}
                              </span>
                            }
                          />
                        </Card>
                      </div>
                    </>
                  )}
                  {reached.retentionCondition?.notEnforcedWarning && (
                    <AlertCallout
                      tone="warn"
                      icon={WarningCircleIcon}
                      title="Retention policy is in check-only mode"
                    >
                      {reached.retentionCondition.message ??
                        'Set enforce=operator or run Prune from Maintenance to reclaim old snapshots.'}
                    </AlertCallout>
                  )}
                  {reached.configured && (
                    <div className="bak-actions-bar">
                      <Button
                        icon={SlidersHorizontalIcon}
                        onClick={() => facts.runCommand(() => setModal({ kind: 'set' }))}
                      >
                        Edit setting
                      </Button>
                      <Button
                        variant="primary"
                        icon={ArrowsClockwiseIcon}
                        onClick={() => facts.runCommand(() => setModal({ kind: 'run' }))}
                      >
                        Run scheduled backup
                      </Button>
                      {reached.enabled ? (
                        <Button
                          icon={PencilSimpleIcon}
                          onClick={() => facts.runCommand(() => setModal({ kind: 'disable' }))}
                        >
                          Disable schedule
                        </Button>
                      ) : null}
                    </div>
                  )}
                </>
              );
            }

            if (subtab === 'snapshots') {
              return (
                <>
                  <div className="bak-source-bar">
                    {repoSourceControls}
                    <label className="data-checkbox-row" htmlFor={allClustersId}>
                      <input
                        id={allClustersId}
                        type="checkbox"
                        checked={allClusters}
                        onChange={(e) => setAllClusters(e.target.checked)}
                      />
                      <span>All clusters</span>
                    </label>
                    <label className="data-checkbox-row" htmlFor={detailsId}>
                      <input
                        id={detailsId}
                        type="checkbox"
                        checked={details}
                        onChange={(e) => setDetails(e.target.checked)}
                      />
                      <span>Include manifest details</span>
                    </label>
                    <Button
                      size={26}
                      icon={LockSimpleIcon}
                      aria-expanded={credsOpen || sourceKind !== 'cluster'}
                      onClick={() => setCredsOpen((v) => !v)}
                    >
                      Credentials
                    </Button>
                    <Button variant="primary" pending={listing} onClick={() => void runList()}>
                      {listing ? (
                        <>
                          <SpinnerGapIcon className="spin" aria-hidden="true" />
                          Loading…
                        </>
                      ) : (
                        <>
                          <ArrowsClockwiseIcon aria-hidden="true" />
                          Load snapshots
                        </>
                      )}
                    </Button>
                    {listing && <Button onClick={() => listRead.cancel()}>Cancel</Button>}
                    <Button
                      icon={PlusIcon}
                      onClick={() => facts.runCommand(() => setModal({ kind: 'export' }))}
                    >
                      Export plaintext
                    </Button>
                  </div>
                  {(credsOpen || sourceKind !== 'cluster') && (
                    <CredsFields
                      draft={listCreds}
                      onChange={setListCreds}
                      title="Repository credentials override (--passphrase / S3 / --credential-file)"
                    />
                  )}
                  {listError !== null && (
                    <AlertCallout tone="err" icon={WarningCircleIcon} title="Snapshot list failed">
                      {listError}
                    </AlertCallout>
                  )}
                  {listing && listReport === null && (
                    <StatePanel
                      icon={SpinnerGapIcon}
                      spin
                      title={listStageTitle}
                      text={listProgressText}
                      actions={<Button onClick={() => listRead.cancel()}>Cancel</Button>}
                    />
                  )}
                  {!listing && listReport === null && listError === null && (
                    <StatePanel
                      title="Load snapshots from repository"
                      text="Choose a repository source above and click Load snapshots to inspect restic history and restore points."
                      actions={
                        <Button variant="primary" onClick={() => void runList()}>
                          Load snapshots
                        </Button>
                      }
                    />
                  )}
                  {listReport !== null && (
                    <>
                      {listing && (
                        <div className="bak-loading-bar" role="status" aria-live="polite">
                          <div className="bak-loading-bar-main">
                            <SpinnerGapIcon className="spin" aria-hidden="true" />
                            <span>
                              {listStageTitle} — {listProgressText}
                            </span>
                          </div>
                          <Button size={26} onClick={() => listRead.cancel()}>
                            Cancel
                          </Button>
                        </div>
                      )}
                      {listReport.hiddenOtherClusterCount > 0 && !listReport.allClusters && (
                        <AlertCallout
                          tone="info"
                          icon={ShieldIcon}
                          title="Hiding other cluster snapshots"
                        >
                          {listReport.hiddenOtherClusterCount} snapshot(s) belonging to other
                          cluster UIDs are hidden. Enable &ldquo;All clusters&rdquo; and reload to
                          view them.
                        </AlertCallout>
                      )}
                      <DataTable
                        label="Backup snapshots"
                        columns={snapshotColumns}
                        rows={sortedSnapshots}
                        rowKey={(r) => r.id}
                        sort={sort}
                        onSort={setSort}
                        onRowClick={(r) => {
                          if (!r.complete) return;
                          facts.runCommand(() => setModal({ kind: 'show', snapshotId: r.id }));
                        }}
                        empty={
                          <StatePanel
                            title="No snapshots found"
                            text={`Repository ${listReport.repo} currently has no matching snapshots.`}
                          />
                        }
                      />
                    </>
                  )}
                </>
              );
            }

            return <div />;
          }}
        </DataReadGate>
      )}
      {renderModals()}
    </div>
  );
}
