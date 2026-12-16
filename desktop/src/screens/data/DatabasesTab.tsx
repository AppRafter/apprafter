// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Data › Shared databases tab (D.8a, WI-1194): inventory table across namespaces,
// inline `data_db_status` detail card, bounded `Create database` wizard, and
// claim-guarded destructive `Remove` confirmation.
import { useQueryClient } from '@tanstack/react-query';
import { type ReactNode, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { AlertCallout } from '../../components/AlertCallout';
import { Button } from '../../components/Button';
import { type DataColumn, DataTable, type SortState } from '../../components/DataTable';
import { ErrorPanel } from '../../components/ErrorPanel';
import {
  DatabaseIcon,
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
  dataDbList as dataDbListWire,
  dataDbStatus as dataDbStatusWire,
  opDiscard,
  opStartDbCreatePrepare,
  opStartDbRemovePrepare,
} from '../../ipc/api';
import type { DbCreateExecuted } from '../../ipc/generated/DbCreateExecuted';
import type { DbCreateForm } from '../../ipc/generated/DbCreateForm';
import type { DbCreatePrepared } from '../../ipc/generated/DbCreatePrepared';
import type { DbRemoveExecuted } from '../../ipc/generated/DbRemoveExecuted';
import type { DbRemoveForm } from '../../ipc/generated/DbRemoveForm';
import type { DbRemovePrepared } from '../../ipc/generated/DbRemovePrepared';
import type { NoDbCreate } from '../../ipc/generated/NoDbCreate';
import type { NoDbRemove } from '../../ipc/generated/NoDbRemove';
import type { OpId } from '../../ipc/generated/OpId';
import type { PlanView } from '../../ipc/generated/PlanView';
import type { SharedDatabaseRow } from '../../ipc/generated/SharedDatabaseRow';
import { holdPlan } from '../../ipc/heldPlans';
import { reportUnlessLocked } from '../../ipc/plans';
import { useDataDbListRead, useDataDbStatusRead } from '../../state/data';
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

export interface DatabasesTabProps {
  readonly facts: DataSectionFacts;
  readonly tabs: ReactNode;
  readonly onCountChange?: (count: number) => void;
  readonly onOpenApp?: ((target: AppNavigationTarget) => void) | undefined;
  readonly prepareCreate?: (form: DbCreateForm) => Promise<OpId>;
  readonly prepareRemove?: (form: DbRemoveForm) => Promise<OpId>;
}

interface DbAddress {
  readonly namespace: string;
  readonly name: string;
}

const NO_SORT: SortState = { column: 'name', direction: 'ascending' };
const SIZE_PRESETS = ['nano', 'small', 'medium', 'large', 'xlarge'] as const;
const PG_EXTENSION_ALLOWLIST = [
  'vector',
  'pg_trgm',
  'pgcrypto',
  'citext',
  'hstore',
  'uuid-ossp',
  'unaccent',
  'btree_gin',
  'btree_gist',
  'intarray',
  'ltree',
] as const;

function noDbCreateText(why: NoDbCreate): string {
  switch (why.why) {
    case 'invalid_name':
      return `Invalid database name '${why.name}': ${why.message}`;
    case 'invalid_namespace':
      return `Invalid namespace '${why.namespace}': ${why.message}`;
    case 'namespace_missing':
      return `Namespace '${why.namespace}' does not exist on this cluster yet.`;
    case 'invalid_type':
      return `Database engine '${why.dbType}' is not supported (choose pg or redis).`;
    case 'persistent_only_for_redis':
      return 'Persistent flag is only supported for Redis databases.';
    case 'extensions_only_for_pg':
      return 'Extensions are only supported for PostgreSQL databases.';
    case 'already_exists':
      return `SharedDatabase '${why.namespace}/${why.name}' already exists.`;
  }
}

function noDbRemoveText(why: NoDbRemove): string {
  switch (why.why) {
    case 'missing':
      return `SharedDatabase '${why.namespace}/${why.name}' was not found.`;
    case 'in_use': {
      const bound =
        why.boundApps !== null && why.boundApps.length > 0
          ? why.boundApps.join(', ')
          : `${why.refCount} active claim(s)`;
      return `Cannot remove '${why.namespace}/${why.name}': still bound by ${bound}. Detach referencing applications first.`;
    }
    case 'unholdable_identity':
      return `Cannot remove '${why.namespace}/${why.name}': missing object identity.`;
  }
}

export function DatabasesTab({
  facts,
  tabs,
  onCountChange,
  onOpenApp,
  prepareCreate = opStartDbCreatePrepare,
  prepareRemove = opStartDbRemovePrepare,
}: DatabasesTabProps): ReactNode {
  const client = useQueryClient();
  const [filter, setFilter] = useState('');
  const [namespaceScope, setNamespaceScope] = useState<string | null>(null);
  const [sort, setSort] = useState<SortState>(NO_SORT);
  const [selected, setSelected] = useState<DbAddress | null>(null);
  const [createOpen, setCreateOpen] = useState(false);
  const [removeTarget, setRemoveTarget] = useState<SharedDatabaseRow | null>(null);

  const listQuery = useDataDbListRead({
    target: facts.target,
    namespace: namespaceScope,
    dataDbList: dataDbListWire,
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

  const invalidateDbs = () => {
    void client.invalidateQueries({ queryKey: ['live', facts.target, 'data-db'] });
    void client.invalidateQueries({ queryKey: ['live', facts.target, 'data-db-status'] });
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
      Create database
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
        r.dbType.toLowerCase().includes(q),
    );
  }, [rows, filter]);

  const columns: readonly DataColumn<SharedDatabaseRow>[] = [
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
      id: 'dbType',
      header: 'Type',
      width: '90px',
      sortValue: (r) => r.dbType,
      cell: (r) => <Tag>{r.dbType}</Tag>,
    },
    {
      id: 'size',
      header: 'Size',
      width: '90px',
      sortValue: (r) => r.size ?? '',
      cell: (r) => <span className="data-cell-mono">{r.size ?? '—'}</span>,
    },
    {
      id: 'ready',
      header: 'Phase',
      width: '120px',
      sortValue: (r) => (r.ready ? 'Ready' : 'NotReady'),
      cell: (r) => (
        <StatusPill tone={r.ready ? 'ok' : 'warn'} dot>
          {r.ready ? 'Ready' : 'Provisioning'}
        </StatusPill>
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
        loadingTitle="Reading shared databases…"
      >
        {(loaded) => (
          <>
            <div className="data-toolbar">
              <div className="data-search">
                <MagnifyingGlassIcon className="data-search-icon" aria-hidden="true" />
                <input
                  type="search"
                  className="data-search-input"
                  placeholder="Filter by name, namespace or engine…"
                  aria-label="Filter shared databases"
                  value={filter}
                  onChange={(e) => setFilter(e.target.value)}
                />
              </div>
              <span className="read-tab-preview-polling">
                {loaded.length === 1 ? '1 database' : `${loaded.length} databases`}
              </span>
            </div>

            {loaded.length === 0 ? (
              <StatePanel
                tone="neutral"
                icon={DatabaseIcon}
                title="No shared databases"
                text={`No SharedDatabase resources were found on ${facts.target}.`}
                actions={
                  <Button
                    variant="primary"
                    icon={PlusIcon}
                    onClick={() => facts.runCommand(() => setCreateOpen(true))}
                  >
                    Create database
                  </Button>
                }
              />
            ) : (
              <DataTable
                label="Shared databases"
                columns={columns}
                rows={filtered}
                rowKey={(r) => `${r.namespace}/${r.name}`}
                sort={sort}
                onSort={setSort}
                onRowClick={(r) => setSelected({ namespace: r.namespace, name: r.name })}
                empty="No shared databases match that filter."
              />
            )}

            {selected !== null && (
              <DatabaseDetailCard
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
        <DbCreateModal
          target={facts.target}
          prepare={prepareCreate}
          onCreated={(ns, name) => {
            invalidateDbs();
            setSelected({ namespace: ns, name });
          }}
          onClose={() => setCreateOpen(false)}
        />
      )}

      {removeTarget !== null && !facts.blocked && !facts.closed && (
        <DbRemoveFlow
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
            invalidateDbs();
          }}
          onClose={() => setRemoveTarget(null)}
        />
      )}
    </DataPageFrame>
  );
}

function DatabaseDetailCard({
  facts,
  address,
  onOpenApp,
  onClose,
}: {
  readonly facts: DataSectionFacts;
  readonly address: DbAddress;
  readonly onOpenApp?: ((target: AppNavigationTarget) => void) | undefined;
  readonly onClose: () => void;
}): ReactNode {
  const query = useDataDbStatusRead({
    target: facts.target,
    namespace: address.namespace,
    name: address.name,
    dataDbStatus: dataDbStatusWire,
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
      aria-label={`SharedDatabase ${address.namespace}/${address.name}`}
    >
      <div className="data-detail-head">
        <div className="data-detail-title">
          <DatabaseIcon aria-hidden="true" />
          <span>
            {address.namespace}/{address.name}
          </span>
        </div>
        <Button size={26} icon={XIcon} onClick={onClose}>
          Close
        </Button>
      </div>
      {read.status === 'pending' && <p>Loading database status…</p>}
      {read.status === 'error' && <ErrorPanel error={read.error} />}
      {read.status === 'ready' &&
        read.value.reach.status === 'reached' &&
        read.value.report !== null &&
        (read.value.report.db === 'missing' ? (
          <AlertCallout tone="warn" title="SharedDatabase missing">
            <p style={{ margin: 0 }}>
              {address.namespace}/{address.name} was no longer present when inspected.
            </p>
          </AlertCallout>
        ) : (
          <>
            {read.value.report.detail.notReadyReason !== null && (
              <AlertCallout tone="warn" title={read.value.report.detail.notReadyReason}>
                <p style={{ margin: 0 }}>
                  {read.value.report.detail.notReadyMessage ??
                    'Database controller reports not ready.'}
                </p>
              </AlertCallout>
            )}
            <KeyValueGrid
              columns={4}
              items={[
                {
                  key: 'type',
                  label: 'Engine',
                  value: read.value.report.detail.dbType,
                  mono: true,
                },
                {
                  key: 'size',
                  label: 'Size',
                  value: read.value.report.detail.size ?? 'default',
                  mono: true,
                },
                {
                  key: 'ready',
                  label: 'Phase',
                  value: read.value.report.detail.ready ? 'Ready' : 'Provisioning',
                },
                {
                  key: 'backing',
                  label: 'Backing',
                  value: read.value.report.detail.backing || '—',
                  title: read.value.report.detail.backing || undefined,
                  mono: true,
                },
                {
                  key: 'extensions',
                  label: 'Extensions',
                  value:
                    read.value.report.detail.extensions.length > 0
                      ? read.value.report.detail.extensions.join(', ')
                      : (read.value.report.detail.extensionUnavailable ?? '—'),
                  title:
                    read.value.report.detail.extensions.length > 0
                      ? read.value.report.detail.extensions.join(', ')
                      : (read.value.report.detail.extensionUnavailable ?? undefined),
                  mono: true,
                  span: 2,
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
                  span: 2,
                },
              ]}
            />
          </>
        ))}
    </section>
  );
}

function DbCreateModal({
  target,
  prepare,
  onCreated,
  onClose,
}: {
  readonly target: string;
  readonly prepare: (form: DbCreateForm) => Promise<OpId>;
  readonly onCreated: (namespace: string, name: string) => void;
  readonly onClose: () => void;
}): ReactNode {
  const scope = useScope();
  const { auth } = usePlatform();
  const [name, setName] = useState('');
  const [namespace, setNamespace] = useState('default');
  const [dbType, setDbType] = useState<'pg' | 'redis'>('pg');
  const [size, setSize] = useState('small');
  const [extensionsRaw, setExtensionsRaw] = useState('');
  const [persistent, setPersistent] = useState(false);

  const [preparing, setPreparing] = useState(false);
  const [plan, setPlan] = useState<PlanView | null>(null);
  const [refusal, setRefusal] = useState<string | null>(null);
  const [receipt, setReceipt] = useState<DbCreateExecuted | null>(null);
  const [failure, showFailure] = useShownFailure();
  const prepareRead = useRead<DbCreatePrepared>();
  const alive = useRef(true);

  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  const discardIfReady = useCallback((prepared: DbCreatePrepared): void => {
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
    const trimmedNs = namespace.trim();
    const trimmedName = name.trim();
    const extensions =
      dbType === 'pg'
        ? extensionsRaw
            .split(',')
            .map((s) => s.trim())
            .filter(Boolean)
        : [];
    const form: DbCreateForm = {
      target,
      name: trimmedName,
      namespace: trimmedNs,
      dbType,
      size: size.trim() ? size.trim() : null,
      extensions,
      persistent: dbType === 'redis' ? persistent : false,
    };

    const prepared = await prepareRead.run(() => prepare(form), discardIfReady);
    setPreparing(false);
    if (prepared === null) return;
    if (!alive.current || scope.gone()) {
      discardIfReady(prepared);
      return;
    }
    if (prepared.prepare === 'refused') {
      setRefusal(noDbCreateText(prepared.why));
      return;
    }
    holdPlan(scope, prepared.plan.opId);
    setPlan(prepared.plan);
  };

  if (plan !== null) {
    return (
      <PlanConfirm
        view={plan}
        title={`Create shared database ${namespace.trim()}/${name.trim()}`}
        confirmLabel="Create database"
        auth={auth}
        onDone={(res) => {
          setPlan(null);
          const out = res as unknown as DbCreateExecuted;
          setReceipt(out);
          if (out.outcome === 'created') {
            onCreated(out.namespace, out.name);
          }
        }}
        onFailed={(error, change) => {
          setPlan(null);
          showFailure(error, change);
        }}
        onClose={() => {
          setPlan(null);
        }}
      />
    );
  }

  if (receipt !== null) {
    const title =
      receipt.outcome === 'created'
        ? `Created ${receipt.namespace}/${receipt.name}`
        : receipt.outcome === 'already_exists'
          ? `${receipt.namespace}/${receipt.name} already existed`
          : 'Create database did not finish';
    return (
      <Modal
        title={title}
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
            ? `SharedDatabase '${receipt.name}' in namespace '${receipt.namespace}' was submitted to ${target}.`
            : receipt.outcome === 'refused_at_door'
              ? noDbCreateText(receipt.why)
              : `Outcome: ${receipt.outcome}`}
        </p>
      </Modal>
    );
  }

  if (failure !== null) {
    return (
      <Modal
        title={failure.change ?? 'Create shared database'}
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
      title="Create shared database"
      sub={`Target: ${target}`}
      width={520}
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
          <AlertCallout tone="err" title="Cannot prepare database">
            <p style={{ margin: 0 }}>{refusal}</p>
          </AlertCallout>
        )}
        <div className="data-form-row">
          <TextField label="Name" value={name} onChange={setName} placeholder="orders-db" />
          <TextField
            label="Namespace"
            value={namespace}
            onChange={setNamespace}
            placeholder="default"
          />
        </div>
        <div className="data-segment">
          <span className="eyebrow">Engine</span>
          <div className="data-segment-row" role="radiogroup" aria-label="Database engine">
            {(['pg', 'redis'] as const).map((eng) => (
              <Button
                key={eng}
                size={28}
                variant={dbType === eng ? 'primary' : 'secondary'}
                onClick={() => setDbType(eng)}
              >
                {eng === 'pg' ? 'PostgreSQL (pg)' : 'Redis (redis)'}
              </Button>
            ))}
          </div>
        </div>
        <div className="data-segment">
          <span className="eyebrow">Size preset</span>
          <fieldset
            className="data-segment-row"
            aria-label="Database size preset"
            style={{ border: 0, padding: 0, margin: 0, flexWrap: 'wrap' }}
          >
            <Button
              size={26}
              variant={size.trim() === '' ? 'primary' : 'secondary'}
              onClick={() => setSize('')}
            >
              Default
            </Button>
            {SIZE_PRESETS.map((preset) => (
              <Button
                key={preset}
                size={26}
                variant={size.trim() === preset ? 'primary' : 'secondary'}
                onClick={() => setSize(preset)}
              >
                {preset}
              </Button>
            ))}
          </fieldset>
        </div>
        {dbType === 'pg' ? (
          <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
            <TextField
              label="PostgreSQL extensions"
              value={extensionsRaw}
              onChange={setExtensionsRaw}
              placeholder="vector, citext"
              hint="Comma-separated extension names; validated against PostgreSQL."
            />
            <fieldset
              className="data-segment-row"
              aria-label="PostgreSQL extension allowlist"
              style={{ border: 0, padding: 0, margin: 0, flexWrap: 'wrap' }}
            >
              {PG_EXTENSION_ALLOWLIST.map((ext) => {
                const current = extensionsRaw
                  .split(',')
                  .map((s) => s.trim())
                  .filter((s) => s !== '');
                const active = current.includes(ext);
                return (
                  <Button
                    key={ext}
                    size={26}
                    variant={active ? 'primary' : 'secondary'}
                    onClick={() => {
                      const next = active ? current.filter((x) => x !== ext) : [...current, ext];
                      setExtensionsRaw(next.join(', '));
                    }}
                  >
                    {ext}
                  </Button>
                );
              })}
            </fieldset>
          </div>
        ) : (
          <label className="data-checkbox-row">
            <input
              type="checkbox"
              checked={persistent}
              onChange={(e) => setPersistent(e.target.checked)}
            />
            <span>Enable persistent RDB/AOF backing (Redis)</span>
          </label>
        )}
      </div>
    </Modal>
  );
}

function DbRemoveFlow({
  target,
  row,
  prepare,
  onRemoved,
  onClose,
}: {
  readonly target: string;
  readonly row: SharedDatabaseRow;
  readonly prepare: (form: DbRemoveForm) => Promise<OpId>;
  readonly onRemoved: () => void;
  readonly onClose: () => void;
}): ReactNode {
  const scope = useScope();
  const { auth } = usePlatform();
  const [plan, setPlan] = useState<PlanView | null>(null);
  const [refusal, setRefusal] = useState<string | null>(null);
  const [receipt, setReceipt] = useState<DbRemoveExecuted | null>(null);
  const [failure, showFailure] = useShownFailure();
  const prepareRead = useRead<DbRemovePrepared>();
  const alive = useRef(true);
  const started = useRef(false);
  const settled = useRef(false);

  const discardIfReady = useCallback((prepared: DbRemovePrepared): void => {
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
        setRefusal(noDbRemoveText(prepared.why));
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
        title={`Remove shared database ${row.namespace}/${row.name}`}
        confirmLabel="Remove database"
        requireText={row.name}
        auth={auth}
        onDone={(res) => {
          settled.current = true;
          setPlan(null);
          const out = res as unknown as DbRemoveExecuted;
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
            ? `SharedDatabase '${receipt.name}' in '${receipt.namespace}' was deleted.`
            : receipt.outcome === 'already_gone'
              ? `SharedDatabase '${receipt.name}' was already absent.`
              : receipt.outcome === 'in_use'
                ? `Refused: database is now bound (${receipt.refCount} active claim(s)).`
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
        title={failure.change ?? 'Remove shared database'}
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
