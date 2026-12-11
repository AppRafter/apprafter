// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Data › Shared volumes tab (D.8b, WI-1195): inventory table across namespaces with D29
// host-vs-volume capacity honesty, inline `data_volume_status` detail card, bounded
// `Create volume` wizard, and claim-guarded destructive `Remove` confirmation.
import { useQueryClient } from '@tanstack/react-query';
import { type ReactNode, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { AlertCallout } from '../../components/AlertCallout';
import { Button } from '../../components/Button';
import { type DataColumn, DataTable, type SortState } from '../../components/DataTable';
import { ErrorPanel } from '../../components/ErrorPanel';
import {
  HardDriveIcon,
  MagnifyingGlassIcon,
  PlusIcon,
  TrashIcon,
  XIcon,
} from '../../components/icons';
import { KeyValueGrid } from '../../components/KeyValueGrid';
import { Modal } from '../../components/Modal';
import { PlanConfirm } from '../../components/PlanConfirm';
import { StatePanel } from '../../components/StatePanel';
import { StatusPill } from '../../components/StatusPill';
import { Tag } from '../../components/Tag';
import { TextField } from '../../components/TextField';
import {
  dataVolumeList as dataVolumeListWire,
  dataVolumeStatus as dataVolumeStatusWire,
  opDiscard,
  opStartVolumeCreatePrepare,
  opStartVolumeRemovePrepare,
} from '../../ipc/api';
import type { NoVolumeCreate } from '../../ipc/generated/NoVolumeCreate';
import type { NoVolumeRemove } from '../../ipc/generated/NoVolumeRemove';
import type { OpId } from '../../ipc/generated/OpId';
import type { PlanView } from '../../ipc/generated/PlanView';
import type { SharedVolumeRow } from '../../ipc/generated/SharedVolumeRow';
import type { VolumeCreateExecuted } from '../../ipc/generated/VolumeCreateExecuted';
import type { VolumeCreateForm } from '../../ipc/generated/VolumeCreateForm';
import type { VolumeCreatePrepared } from '../../ipc/generated/VolumeCreatePrepared';
import type { VolumeRemoveExecuted } from '../../ipc/generated/VolumeRemoveExecuted';
import type { VolumeRemoveForm } from '../../ipc/generated/VolumeRemoveForm';
import type { VolumeRemovePrepared } from '../../ipc/generated/VolumeRemovePrepared';
import { holdPlan } from '../../ipc/heldPlans';
import { reportUnlessLocked } from '../../ipc/plans';
import { useDataVolumeListRead, useDataVolumeStatusRead } from '../../state/data';
import { usePlatform } from '../../state/platform';
import { useRead } from '../../state/read';
import { useScope } from '../../state/scope';
import { useShownFailure } from '../../state/shownFailure';
import type { AppNavigationTarget } from '../apps/AppsScreenHost';
import { plainError } from '../apps/add/words';
import { BoundClaimsList } from './BoundClaimsList';
import {
  DataNamespaceScopeBar,
  DataPageFrame,
  DataReadGate,
  type DataSectionFacts,
  dataReadView,
  useDataReadChrome,
} from './dataReadChrome';

export interface VolumesTabProps {
  readonly facts: DataSectionFacts;
  readonly tabs: ReactNode;
  readonly onCountChange?: (count: number) => void;
  readonly onOpenApp?: ((target: AppNavigationTarget) => void) | undefined;
  readonly prepareCreate?: (form: VolumeCreateForm) => Promise<OpId>;
  readonly prepareRemove?: (form: VolumeRemoveForm) => Promise<OpId>;
}

interface VolumeAddress {
  readonly namespace: string;
  readonly name: string;
}

const NO_SORT: SortState = { column: 'name', direction: 'ascending' };

function formatBytes(bytes: number): string {
  const gib = 1024 * 1024 * 1024;
  const mib = 1024 * 1024;
  if (bytes >= gib) return `${(bytes / gib).toFixed(1)} GiB`;
  if (bytes >= mib) return `${(bytes / mib).toFixed(1)} MiB`;
  return `${bytes} B`;
}

function capacityText(
  usedBytes: number | null,
  capacityBytes: number | null,
  scope: string | null,
): string {
  if (usedBytes === null || capacityBytes === null) return '—';
  const summary = `${formatBytes(usedBytes)} / ${formatBytes(capacityBytes)}`;
  return scope === 'host' ? `${summary} (host disk)` : summary;
}

function noVolumeCreateText(why: NoVolumeCreate): string {
  switch (why.why) {
    case 'invalid_name':
      return `Invalid volume name '${why.name}': ${why.message}`;
    case 'invalid_namespace':
      return `Invalid namespace '${why.namespace}': ${why.message}`;
    case 'invalid_size':
      return `Invalid size '${why.size}': ${why.message}`;
    case 'namespace_missing':
      return `Namespace '${why.namespace}' does not exist on this cluster yet.`;
    case 'already_exists':
      return `SharedVolume '${why.namespace}/${why.name}' already exists.`;
  }
}

function noVolumeRemoveText(why: NoVolumeRemove): string {
  switch (why.why) {
    case 'missing':
      return `SharedVolume '${why.namespace}/${why.name}' was not found.`;
    case 'in_use': {
      const bound =
        why.boundApps !== null && why.boundApps.length > 0
          ? why.boundApps.join(', ')
          : `${why.refCount} active claim(s)`;
      return `Cannot remove '${why.namespace}/${why.name}': still referenced by ${bound}.`;
    }
    case 'unholdable_identity':
      return `Cannot remove '${why.namespace}/${why.name}': missing object identity.`;
  }
}

export function VolumesTab({
  facts,
  tabs,
  onCountChange,
  onOpenApp,
  prepareCreate = opStartVolumeCreatePrepare,
  prepareRemove = opStartVolumeRemovePrepare,
}: VolumesTabProps): ReactNode {
  const client = useQueryClient();
  const [filter, setFilter] = useState('');
  const [namespaceScope, setNamespaceScope] = useState<string | null>(null);
  const [sort, setSort] = useState<SortState>(NO_SORT);
  const [selected, setSelected] = useState<VolumeAddress | null>(null);
  const [createOpen, setCreateOpen] = useState(false);
  const [removeTarget, setRemoveTarget] = useState<SharedVolumeRow | null>(null);

  const listQuery = useDataVolumeListRead({
    target: facts.target,
    namespace: namespaceScope,
    dataVolumeList: dataVolumeListWire,
    nextReadId: facts.owner.nextReadId,
    readCancel: facts.owner.readApi.readCancel,
    onCancelError: facts.owner.onCancelError,
    refresh: facts.refresh,
    live: facts.live,
    visibility: facts.visibility,
    pauseHidden: facts.pauseHidden,
  });
  const listRead = dataReadView(listQuery, facts.owner);

  const rows =
    listRead.status === 'ready' &&
    listRead.value.reach.status === 'reached' &&
    listRead.value.report !== null
      ? listRead.value.report
      : null;

  useEffect(() => {
    if (rows !== null) onCountChange?.(rows.length);
  }, [rows, onCountChange]);

  const invalidateVolumes = () => {
    void client.invalidateQueries({ queryKey: ['live', facts.target, 'data-volume'] });
    void client.invalidateQueries({ queryKey: ['live', facts.target, 'data-volume-status'] });
  };

  const disabled = facts.blocked || facts.closed || rows === null;
  const chrome = useDataReadChrome(
    listQuery,
    facts,
    <Button
      variant="primary"
      icon={PlusIcon}
      disabled={disabled}
      onClick={() => facts.runCommand(() => setCreateOpen(true))}
    >
      Create volume
    </Button>,
  );

  const filtered = useMemo(() => {
    if (rows === null) return [];
    const q = filter.trim().toLowerCase();
    if (q.length === 0) return rows;
    return rows.filter(
      (r) =>
        r.name.toLowerCase().includes(q) ||
        r.namespace.toLowerCase().includes(q) ||
        r.size.toLowerCase().includes(q),
    );
  }, [rows, filter]);

  const columns: readonly DataColumn<SharedVolumeRow>[] = [
    {
      id: 'name',
      header: 'Name',
      sortValue: (r) => r.name,
      cell: (r) => <span className="data-cell-mono">{r.name}</span>,
    },
    {
      id: 'namespace',
      header: 'Namespace',
      sortValue: (r) => r.namespace,
      cell: (r) => <span className="data-cell-mono">{r.namespace}</span>,
    },
    {
      id: 'size',
      header: 'Size',
      width: '90px',
      sortValue: (r) => r.size,
      cell: (r) => <Tag>{r.size}</Tag>,
    },
    {
      id: 'ready',
      header: 'Phase',
      width: '120px',
      sortValue: (r) => (r.ready ? 'Ready' : 'Pending'),
      cell: (r) => (
        <StatusPill tone={r.ready ? 'ok' : 'warn'} dot>
          {r.ready ? 'Ready' : 'Provisioning'}
        </StatusPill>
      ),
    },
    {
      id: 'capacity',
      header: 'Capacity',
      sortValue: (r) => r.usedBytes ?? -1,
      cell: (r) => (
        <div className="data-chips">
          <span className="data-cell-mono">
            {capacityText(r.usedBytes, r.capacityBytes, r.capacityScope)}
          </span>
          {r.capacityWarning !== null && (
            <StatusPill tone="warn" dot>
              Capacity warning
            </StatusPill>
          )}
        </div>
      ),
    },
    {
      id: 'boundApps',
      header: 'Bound apps',
      sortValue: (r) => r.refCount,
      cell: (r) => (
        <BoundClaimsList
          boundClaims={r.boundClaims}
          boundApps={r.boundApps}
          refCount={r.refCount}
          onOpenApp={onOpenApp}
          mode="table"
        />
      ),
    },
    {
      id: 'actions',
      header: 'Actions',
      align: 'end',
      width: '180px',
      cell: (r) => {
        const inUse = r.refCount > 0 || (r.boundApps?.length ?? 0) > 0;
        const removeReason = inUse
          ? `Bound to ${(r.boundApps?.length ?? 0) > 0 ? r.boundApps?.join(', ') : `${r.refCount} active claim(s)`}`
          : undefined;
        return (
          <div className="data-row-actions">
            <Button size={26} onClick={() => setSelected({ namespace: r.namespace, name: r.name })}>
              Inspect
            </Button>
            <Button
              size={26}
              variant="danger"
              icon={TrashIcon}
              disabled={inUse || facts.blocked || facts.closed}
              title={removeReason}
              onClick={() => facts.runCommand(() => setRemoveTarget(r))}
            >
              Remove
            </Button>
          </div>
        );
      },
    },
  ];

  return (
    <DataPageFrame target={facts.target} controls={chrome.controls} tabs={tabs}>
      <DataNamespaceScopeBar namespace={namespaceScope} onChangeNamespace={setNamespaceScope} />
      <DataReadGate
        read={listRead}
        target={facts.target}
        lastContact={facts.lastContact}
        now={facts.now}
        actions={chrome.actions}
        loadingTitle="Reading shared volumes…"
      >
        {(loaded) => (
          <>
            <div className="data-toolbar">
              <div className="data-search">
                <MagnifyingGlassIcon className="data-search-icon" aria-hidden="true" />
                <input
                  type="search"
                  className="data-search-input"
                  placeholder="Filter by name, namespace or size…"
                  aria-label="Filter shared volumes"
                  value={filter}
                  onChange={(e) => setFilter(e.target.value)}
                />
              </div>
              <span className="read-tab-preview-polling">
                {loaded.length === 1 ? '1 volume' : `${loaded.length} volumes`}
              </span>
            </div>

            {loaded.length === 0 ? (
              <StatePanel
                tone="neutral"
                icon={HardDriveIcon}
                title="No shared volumes"
                text={`No SharedVolume resources were found on ${facts.target}.`}
                actions={
                  <Button
                    variant="primary"
                    icon={PlusIcon}
                    onClick={() => facts.runCommand(() => setCreateOpen(true))}
                  >
                    Create volume
                  </Button>
                }
              />
            ) : (
              <DataTable
                label="Shared volumes"
                columns={columns}
                rows={filtered}
                rowKey={(r) => `${r.namespace}/${r.name}`}
                sort={sort}
                onSort={setSort}
                onRowClick={(r) => setSelected({ namespace: r.namespace, name: r.name })}
                empty="No shared volumes match that filter."
              />
            )}

            {selected !== null && (
              <VolumeDetailCard
                facts={facts}
                address={selected}
                onOpenApp={onOpenApp}
                onClose={() => setSelected(null)}
              />
            )}
          </>
        )}
      </DataReadGate>

      {createOpen && !facts.blocked && !facts.closed && (
        <VolumeCreateModal
          target={facts.target}
          prepare={prepareCreate}
          onCreated={(ns, name) => {
            invalidateVolumes();
            setSelected({ namespace: ns, name });
          }}
          onClose={() => setCreateOpen(false)}
        />
      )}

      {removeTarget !== null && !facts.blocked && !facts.closed && (
        <VolumeRemoveFlow
          target={facts.target}
          row={removeTarget}
          prepare={prepareRemove}
          onRemoved={() => {
            if (
              selected?.namespace === removeTarget.namespace &&
              selected?.name === removeTarget.name
            ) {
              setSelected(null);
            }
            invalidateVolumes();
          }}
          onClose={() => setRemoveTarget(null)}
        />
      )}
    </DataPageFrame>
  );
}

function VolumeDetailCard({
  facts,
  address,
  onOpenApp,
  onClose,
}: {
  readonly facts: DataSectionFacts;
  readonly address: VolumeAddress;
  readonly onOpenApp?: ((target: AppNavigationTarget) => void) | undefined;
  readonly onClose: () => void;
}): ReactNode {
  const query = useDataVolumeStatusRead({
    target: facts.target,
    namespace: address.namespace,
    name: address.name,
    dataVolumeStatus: dataVolumeStatusWire,
    nextReadId: facts.owner.nextReadId,
    readCancel: facts.owner.readApi.readCancel,
    onCancelError: facts.owner.onCancelError,
    refresh: facts.refresh,
    live: facts.live,
    visibility: facts.visibility,
    pauseHidden: facts.pauseHidden,
  });
  const read = dataReadView(query, facts.owner);

  return (
    <section
      className="data-detail-card"
      aria-label={`SharedVolume ${address.namespace}/${address.name}`}
    >
      <div className="data-detail-head">
        <div className="data-detail-title">
          <HardDriveIcon aria-hidden="true" />
          <span>
            {address.namespace}/{address.name}
          </span>
        </div>
        <Button size={26} icon={XIcon} onClick={onClose}>
          Close
        </Button>
      </div>
      {read.status === 'pending' && <p>Loading volume status…</p>}
      {read.status === 'error' && <ErrorPanel error={read.error} />}
      {read.status === 'ready' &&
        read.value.reach.status === 'reached' &&
        read.value.report !== null &&
        (read.value.report.volume === 'missing' ? (
          <AlertCallout tone="warn" title="SharedVolume missing">
            <p style={{ margin: 0 }}>
              {address.namespace}/{address.name} was no longer present when inspected.
            </p>
          </AlertCallout>
        ) : (
          <>
            {read.value.report.detail.capacityWarning !== null && (
              <AlertCallout tone="warn" title="Capacity warning">
                <p style={{ margin: 0 }}>{read.value.report.detail.capacityWarning}</p>
              </AlertCallout>
            )}
            <KeyValueGrid
              columns={4}
              items={[
                { key: 'size', label: 'Size', value: read.value.report.detail.size, mono: true },
                {
                  key: 'ready',
                  label: 'Phase',
                  value: read.value.report.detail.ready ? 'Ready' : 'Provisioning',
                },
                {
                  key: 'pvc',
                  label: 'PVC ref',
                  value: read.value.report.detail.pvcRef ?? '—',
                  title: read.value.report.detail.pvcRef ?? undefined,
                  mono: true,
                },
                {
                  key: 'scope',
                  label:
                    read.value.report.detail.capacityScope === 'host'
                      ? 'Host disk (shared local-path)'
                      : 'Measured usage',
                  value: capacityText(
                    read.value.report.detail.usedBytes,
                    read.value.report.detail.capacityBytes,
                    read.value.report.detail.capacityScope,
                  ),
                  mono: true,
                },
                {
                  key: 'claims',
                  label: 'Bound claims',
                  value: (
                    <BoundClaimsList
                      boundClaims={read.value.report.detail.boundClaims}
                      boundApps={read.value.report.detail.boundApps}
                      refCount={read.value.report.detail.refCount}
                      onOpenApp={onOpenApp}
                      mode="detail"
                    />
                  ),
                  wrap: true,
                  span: 4,
                },
              ]}
            />
          </>
        ))}
    </section>
  );
}

function VolumeCreateModal({
  target,
  prepare,
  onCreated,
  onClose,
}: {
  readonly target: string;
  readonly prepare: (form: VolumeCreateForm) => Promise<OpId>;
  readonly onCreated: (namespace: string, name: string) => void;
  readonly onClose: () => void;
}): ReactNode {
  const scope = useScope();
  const { auth } = usePlatform();
  const [name, setName] = useState('');
  const [namespace, setNamespace] = useState('default');
  const [size, setSize] = useState('5Gi');
  const [preparing, setPreparing] = useState(false);
  const [plan, setPlan] = useState<PlanView | null>(null);
  const [refusal, setRefusal] = useState<string | null>(null);
  const [receipt, setReceipt] = useState<VolumeCreateExecuted | null>(null);
  const [failure, showFailure] = useShownFailure();
  const prepareRead = useRead<VolumeCreatePrepared>();
  const alive = useRef(true);

  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  const discardIfReady = useCallback((prepared: VolumeCreatePrepared): void => {
    if (prepared.prepare !== 'ready') return;
    opDiscard(prepared.plan.opId).catch(reportUnlessLocked(`op_discard ${prepared.plan.opId}`));
  }, []);

  const prepareState = prepareRead.state;
  useEffect(() => {
    if (!alive.current || scope.gone()) return;
    if (prepareState.status === 'failed') showFailure(prepareState.error);
    else if (prepareState.status === 'cancelled') {
      setRefusal('Preparation was cancelled before it completed.');
    }
  }, [prepareState, scope, showFailure]);

  const handlePrepare = async () => {
    if (preparing) return;
    setRefusal(null);
    showFailure(null);
    setPreparing(true);
    const form: VolumeCreateForm = {
      target,
      name: name.trim(),
      namespace: namespace.trim(),
      size: size.trim(),
    };
    const prepared = await prepareRead.run(() => prepare(form), discardIfReady);
    setPreparing(false);
    if (prepared === null) return;
    if (!alive.current || scope.gone()) {
      discardIfReady(prepared);
      return;
    }
    if (prepared.prepare === 'refused') {
      setRefusal(noVolumeCreateText(prepared.why));
      return;
    }
    holdPlan(scope, prepared.plan.opId);
    setPlan(prepared.plan);
  };

  if (plan !== null) {
    return (
      <PlanConfirm
        view={plan}
        title={`Create shared volume ${namespace.trim()}/${name.trim()}`}
        confirmLabel="Create volume"
        auth={auth}
        onDone={(res) => {
          setPlan(null);
          const out = res as unknown as VolumeCreateExecuted;
          setReceipt(out);
          if (out.outcome === 'created') onCreated(out.namespace, out.name);
        }}
        onFailed={(error, change) => {
          setPlan(null);
          showFailure(error, change);
        }}
        onClose={() => setPlan(null)}
      />
    );
  }

  if (receipt !== null) {
    return (
      <Modal
        title={
          receipt.outcome === 'created'
            ? `Created ${receipt.namespace}/${receipt.name}`
            : `Create volume ${receipt.outcome}`
        }
        width={480}
        layer="form"
        onClose={onClose}
        footer={
          <Button variant="primary" onClick={onClose}>
            Done
          </Button>
        }
      >
        <p style={{ margin: 0 }}>
          {receipt.outcome === 'created'
            ? `SharedVolume '${receipt.name}' in namespace '${receipt.namespace}' was submitted to ${target}.`
            : receipt.outcome === 'refused_at_door'
              ? noVolumeCreateText(receipt.why)
              : `Outcome: ${receipt.outcome}`}
        </p>
      </Modal>
    );
  }

  if (failure !== null) {
    return (
      <Modal
        title={failure.change ?? 'Create shared volume'}
        width={560}
        layer="form"
        onClose={onClose}
        footer={<Button onClick={onClose}>Close</Button>}
      >
        <ErrorPanel error={failure.error} />
      </Modal>
    );
  }

  return (
    <Modal
      title="Create shared volume"
      sub={`Target: ${target}`}
      width={500}
      layer="form"
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose} disabled={preparing}>
            Cancel
          </Button>
          <Button variant="primary" onClick={() => void handlePrepare()} disabled={preparing}>
            {preparing ? 'Preparing…' : 'Review plan'}
          </Button>
        </>
      }
    >
      <div className="data-form">
        {refusal !== null && (
          <AlertCallout tone="err" title="Cannot prepare volume">
            <p style={{ margin: 0 }}>{refusal}</p>
          </AlertCallout>
        )}
        <div className="data-form-row">
          <TextField label="Name" value={name} onChange={setName} placeholder="uploads" />
          <TextField
            label="Namespace"
            value={namespace}
            onChange={setNamespace}
            placeholder="default"
          />
        </div>
        <TextField
          label="Storage size"
          value={size}
          onChange={setSize}
          placeholder="5Gi"
          hint="Kubernetes quantity such as 5Gi or 500Mi."
        />
      </div>
    </Modal>
  );
}

function VolumeRemoveFlow({
  target,
  row,
  prepare,
  onRemoved,
  onClose,
}: {
  readonly target: string;
  readonly row: SharedVolumeRow;
  readonly prepare: (form: VolumeRemoveForm) => Promise<OpId>;
  readonly onRemoved: () => void;
  readonly onClose: () => void;
}): ReactNode {
  const scope = useScope();
  const { auth } = usePlatform();
  const [plan, setPlan] = useState<PlanView | null>(null);
  const [refusal, setRefusal] = useState<string | null>(null);
  const [receipt, setReceipt] = useState<VolumeRemoveExecuted | null>(null);
  const [failure, showFailure] = useShownFailure();
  const prepareRead = useRead<VolumeRemovePrepared>();
  const alive = useRef(true);
  const started = useRef(false);
  const settled = useRef(false);

  const discardIfReady = useCallback((prepared: VolumeRemovePrepared): void => {
    if (prepared.prepare !== 'ready') return;
    opDiscard(prepared.plan.opId).catch(reportUnlessLocked(`op_discard ${prepared.plan.opId}`));
  }, []);

  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  useEffect(() => {
    if (started.current) return;
    started.current = true;
    void (async () => {
      const prepared = await prepareRead.run(
        () => prepare({ target, namespace: row.namespace, name: row.name }),
        discardIfReady,
      );
      if (prepared === null) return;
      if (!alive.current || scope.gone()) {
        discardIfReady(prepared);
        return;
      }
      if (prepared.prepare === 'refused') {
        setRefusal(noVolumeRemoveText(prepared.why));
        return;
      }
      holdPlan(scope, prepared.plan.opId);
      setPlan(prepared.plan);
    })();
  }, [discardIfReady, prepare, prepareRead, row.name, row.namespace, scope, target]);

  const prepareState = prepareRead.state;
  useEffect(() => {
    if (!alive.current || scope.gone()) return;
    if (prepareState.status === 'failed') showFailure(prepareState.error);
    else if (prepareState.status === 'cancelled') showFailure(plainError('Preparation cancelled.'));
  }, [prepareState, scope, showFailure]);

  if (plan !== null) {
    return (
      <PlanConfirm
        view={plan}
        title={`Remove shared volume ${row.namespace}/${row.name}`}
        confirmLabel="Remove volume"
        requireText={row.name}
        auth={auth}
        onDone={(res) => {
          settled.current = true;
          setPlan(null);
          const out = res as unknown as VolumeRemoveExecuted;
          setReceipt(out);
          if (out.outcome === 'removed' || out.outcome === 'already_gone') {
            onRemoved();
          }
        }}
        onFailed={(error, change) => {
          settled.current = true;
          setPlan(null);
          showFailure(error, change);
        }}
        onClose={() => {
          setPlan(null);
          if (!settled.current) onClose();
        }}
      />
    );
  }

  if (receipt !== null) {
    return (
      <Modal
        title={`Remove ${row.namespace}/${row.name}`}
        width={480}
        layer="form"
        onClose={onClose}
        footer={
          <Button variant="primary" onClick={onClose}>
            Done
          </Button>
        }
      >
        <p style={{ margin: 0 }}>
          {receipt.outcome === 'removed'
            ? `SharedVolume '${receipt.name}' in '${receipt.namespace}' was deleted.`
            : receipt.outcome === 'already_gone'
              ? `SharedVolume '${receipt.name}' was already absent.`
              : receipt.outcome === 'in_use'
                ? `Refused: volume is now bound (${receipt.refCount} active claim(s)).`
                : `Outcome: ${receipt.outcome}`}
        </p>
      </Modal>
    );
  }

  if (refusal !== null) {
    return (
      <Modal
        title={`Cannot remove ${row.namespace}/${row.name}`}
        width={520}
        layer="form"
        onClose={onClose}
        footer={<Button onClick={onClose}>Close</Button>}
      >
        <AlertCallout tone="warn" title="Removal blocked">
          <p style={{ margin: 0 }}>{refusal}</p>
        </AlertCallout>
      </Modal>
    );
  }

  if (failure !== null) {
    return (
      <Modal
        title={failure.change ?? 'Remove shared volume'}
        width={560}
        layer="form"
        onClose={onClose}
        footer={<Button onClick={onClose}>Close</Button>}
      >
        <ErrorPanel error={failure.error} />
      </Modal>
    );
  }

  return (
    <Modal
      title={`Checking ${row.namespace}/${row.name}…`}
      width={420}
      layer="form"
      onClose={onClose}
    >
      <p style={{ margin: 0 }}>Checking active ResourceClaims before preparing removal plan…</p>
    </Modal>
  );
}
