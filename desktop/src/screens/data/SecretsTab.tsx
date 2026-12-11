// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// SealedSecrets tab (`secret list`, `secret seal`, `secret remove` — D.8c / WI-1196).
import { useQueryClient } from '@tanstack/react-query';
import { type ReactNode, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { Badge } from '../../components/Badge';
import { Button } from '../../components/Button';
import { type DataColumn, DataTable, type SortState, sortRows } from '../../components/DataTable';
import { ErrorPanel } from '../../components/ErrorPanel';
import {
  CheckCircleIcon,
  CopyIcon,
  LockSimpleIcon,
  MagnifyingGlassIcon,
  PlusIcon,
  TrashIcon,
  WarningCircleIcon,
} from '../../components/icons';
import { Modal } from '../../components/Modal';
import { PlanConfirm } from '../../components/PlanConfirm';
import { StatePanel } from '../../components/StatePanel';
import { TextField } from '../../components/TextField';
import * as api from '../../ipc/api';
import { uiErrorOf } from '../../ipc/api';
import { copyText } from '../../ipc/clipboard';
import type { NoSecretRemove } from '../../ipc/generated/NoSecretRemove';
import type { NoSecretSeal } from '../../ipc/generated/NoSecretSeal';
import type { OpId } from '../../ipc/generated/OpId';
import type { PlanView } from '../../ipc/generated/PlanView';
import type { SealedSecretRow } from '../../ipc/generated/SealedSecretRow';
import type { SecretRemoveExecuted } from '../../ipc/generated/SecretRemoveExecuted';
import type { SecretRemovePrepared } from '../../ipc/generated/SecretRemovePrepared';
import type { SecretSealExecuted } from '../../ipc/generated/SecretSealExecuted';
import type { SecretSealPrepared } from '../../ipc/generated/SecretSealPrepared';
import { attach, discard, useOperation } from '../../ipc/operations';
import { useDataSecretListRead } from '../../state/data';
import { usePlatform } from '../../state/platform';
import { useShownFailure } from '../../state/shownFailure';
import { formatLocalTimestamp } from '../../state/timestamps';
import {
  DataNamespaceScopeBar,
  DataPageFrame,
  DataReadGate,
  type DataSectionFacts,
  dataReadView,
  useDataReadChrome,
} from './dataReadChrome';

const SECRET_TYPE_PRESETS = [
  'Opaque',
  'kubernetes.io/tls',
  'kubernetes.io/dockerconfigjson',
  'kubernetes.io/basic-auth',
] as const;

export interface SecretsTabProps {
  readonly facts: DataSectionFacts;
  readonly tabs: ReactNode;
  readonly onCountChange: (count: number) => void;
}

interface KeyValueEntry {
  readonly id: number;
  key: string;
  value: string;
}

function describeNoSecretSeal(why: NoSecretSeal): string {
  switch (why.why) {
    case 'invalid_name':
    case 'invalid_namespace':
    case 'invalid_key':
      return why.message;
    case 'empty_entries':
      return 'Add at least one key/value pair to seal.';
    case 'duplicate_key':
      return `Duplicate key '${why.key}'. Each key may appear only once.`;
    case 'namespace_missing':
      return `Namespace '${why.namespace}' does not exist on the cluster. Check "Create missing namespace" to opt in.`;
  }
}

function describeNoSecretRemove(why: NoSecretRemove): string {
  switch (why.why) {
    case 'namespace_missing':
      return `Namespace '${why.namespace}' does not exist on the cluster.`;
    case 'missing':
      return `SealedSecret '${why.namespace}/${why.name}' was not found on the cluster.`;
  }
}

function describeSealOutcome(out: SecretSealExecuted): {
  readonly ok: boolean;
  readonly text: string;
} {
  switch (out.outcome) {
    case 'sealed': {
      const nsNote = out.createdNamespace ? ' (created namespace)' : '';
      return {
        ok: true,
        text: `Sealed secret '${out.namespace}/${out.name}'${nsNote}.`,
      };
    }
    case 'rendered_yaml':
      return {
        ok: true,
        text: `Rendered encrypted SealedSecret YAML for '${out.namespace}/${out.name}' (${out.secretType}); cluster was not modified.`,
      };
    case 'refused':
      return { ok: false, text: `Cluster refused write (${out.kind}).` };
    case 'cert_unavailable':
      return {
        ok: false,
        text: `Sealed-secrets controller certificate unavailable (${out.kind}).`,
      };
    case 'invalid_controller_cert':
      return { ok: false, text: 'Sealed-secrets controller returned an invalid certificate.' };
    case 'unknown':
      return {
        ok: false,
        text: 'Outcome unknown because cluster confirmation did not arrive.',
      };
    case 'refused_at_door':
      return { ok: false, text: describeNoSecretSeal(out.why) };
    case 'wrong_target':
      return {
        ok: false,
        text: `Target switched from '${out.carried}' to '${out.expected}'. Re-review before sealing.`,
      };
  }
}

function describeRemoveOutcome(out: SecretRemoveExecuted): {
  readonly ok: boolean;
  readonly text: string;
} {
  switch (out.outcome) {
    case 'removed':
      return { ok: true, text: `Removed secret '${out.namespace}/${out.name}'.` };
    case 'already_gone':
      return { ok: true, text: `Secret '${out.namespace}/${out.name}' was already gone.` };
    case 'refused':
      return { ok: false, text: `Cluster refused deletion (${out.kind}).` };
    case 'unknown':
      return { ok: false, text: 'Deletion outcome unknown; refresh to confirm state.' };
    case 'wrong_target':
      return {
        ok: false,
        text: `Target switched from '${out.carried}' to '${out.expected}'.`,
      };
  }
}

function restartAdvisoryText(apps: readonly string[] | null): string | null {
  if (apps === null) {
    return 'Unable to verify consuming workloads automatically. Restart any pods referencing this secret so mounted environment variables reload.';
  }
  if (apps.length === 0) return null;
  return `Consuming applications (${apps.join(', ')}) read Secret env vars at startup — restart their workloads so new values take effect.`;
}

interface SealPreparedReady {
  readonly overwriting: boolean;
  readonly existingKeys: readonly string[];
  readonly consumerApps: readonly string[] | null;
  readonly plan: PlanView;
}

interface SealSecretModalProps {
  readonly target: string;
  readonly initialRow: SealedSecretRow | null;
  readonly onSealed: (executed: SecretSealExecuted) => void;
  readonly onClose: () => void;
}

function SealSecretModal({ target, initialRow, onSealed, onClose }: SealSecretModalProps) {
  const { auth } = usePlatform();
  const queryClient = useQueryClient();
  const initialEntries: KeyValueEntry[] =
    initialRow !== null && initialRow.keys.length > 0
      ? initialRow.keys.map((key, idx) => ({ id: idx + 1, key, value: '' }))
      : [{ id: 1, key: '', value: '' }];
  const nextEntryId = useRef(initialEntries.length + 1);
  const settled = useRef(false);
  const [name, setName] = useState(initialRow?.name ?? '');
  const [namespace, setNamespace] = useState(initialRow?.namespace ?? 'default');
  const [secretType, setSecretType] = useState('Opaque');
  const [stdoutOnly, setStdoutOnly] = useState(false);
  const [copiedYaml, setCopiedYaml] = useState(false);
  const [entries, setEntries] = useState<KeyValueEntry[]>(initialEntries);
  const [createNamespace, setCreateNamespace] = useState(false);
  const [namespacePrompted, setNamespacePrompted] = useState(false);
  const [prepareOpId, setPrepareOpId] = useState<OpId | null>(null);
  const [preparing, setPreparing] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const [ready, setReady] = useState<SealPreparedReady | null>(null);
  const [receipt, setReceipt] = useState<SecretSealExecuted | null>(null);
  const [transportError, showTransportError] = useShownFailure();

  useEffect(() => {
    if (prepareOpId === null) return;
    return attach(prepareOpId);
  }, [prepareOpId]);

  const prepareView = useOperation(prepareOpId ?? -1);

  useEffect(() => {
    if (prepareOpId === null || prepareView?.end === undefined || prepareView.end === null) return;
    const end = prepareView.end;
    const finishedOpId = prepareOpId;
    setPrepareOpId(null);
    setPreparing(false);
    void discard(finishedOpId);

    if (end.state === 'failed') {
      showTransportError(end.error);
      return;
    }
    if (end.outcome.status !== 'completed') {
      setRefusal('Preparation was cancelled before finishing.');
      return;
    }
    const prepared = end.outcome.result as unknown as SecretSealPrepared;
    if (prepared.prepare === 'refused') {
      if (prepared.why.why === 'namespace_missing') {
        setNamespacePrompted(true);
      }
      setRefusal(describeNoSecretSeal(prepared.why));
      return;
    }
    setReady({
      overwriting: prepared.overwriting,
      existingKeys: prepared.existingKeys,
      consumerApps: prepared.consumerApps,
      plan: prepared.plan,
    });
  }, [prepareOpId, prepareView, showTransportError]);

  const handleClose = useCallback(() => {
    setEntries([]);
    if (prepareOpId !== null) {
      void api.opCancel(prepareOpId);
      setPrepareOpId(null);
    }
    if (receipt !== null && receipt.outcome === 'sealed') {
      onSealed(receipt);
      return;
    }
    onClose();
  }, [onClose, onSealed, prepareOpId, receipt]);

  const startPrepare = async () => {
    showTransportError(null);
    setRefusal(null);
    setPreparing(true);
    try {
      const trimmedType = secretType.trim();
      const opId = await api.opStartSecretSealPrepare({
        target,
        namespace,
        name,
        entries: entries.map((e) => ({ key: e.key, value: e.value })),
        createNamespace: stdoutOnly ? false : createNamespace,
        ...(trimmedType !== '' && trimmedType !== 'Opaque' ? { secretType: trimmedType } : {}),
        ...(stdoutOnly ? { stdoutOnly: true } : {}),
      });
      setPrepareOpId(opId);
    } catch (reason) {
      setPreparing(false);
      showTransportError(uiErrorOf(reason));
    }
  };

  if (receipt !== null) {
    const summary = describeSealOutcome(receipt);
    const advisory =
      receipt.outcome === 'sealed' ? restartAdvisoryText(receipt.consumerApps) : null;
    const modalTitle =
      receipt.outcome === 'rendered_yaml'
        ? `Rendered SealedSecret YAML · ${receipt.namespace}/${receipt.name}`
        : `Seal secret · ${namespace.trim()}/${name.trim()}`;
    return (
      <Modal
        title={modalTitle}
        icon={summary.ok ? CheckCircleIcon : WarningCircleIcon}
        width={receipt.outcome === 'rendered_yaml' ? 660 : 520}
        onClose={handleClose}
        footer={
          <>
            {receipt.outcome === 'rendered_yaml' && (
              <Button
                variant="secondary"
                icon={CopyIcon}
                onClick={() => {
                  void copyText(receipt.yaml).then(
                    () => setCopiedYaml(true),
                    () => setCopiedYaml(false),
                  );
                }}
              >
                {copiedYaml ? 'Copied YAML' : 'Copy YAML'}
              </Button>
            )}
            <Button variant="primary" onClick={handleClose}>
              Done
            </Button>
          </>
        }
      >
        <div className="data-form">
          <StatePanel
            tone={summary.ok ? 'ok' : 'warn'}
            icon={summary.ok ? CheckCircleIcon : WarningCircleIcon}
            title={
              receipt.outcome === 'rendered_yaml'
                ? 'YAML rendered'
                : summary.ok
                  ? 'Secret sealed'
                  : 'Seal incomplete'
            }
            text={summary.text}
          />
          {receipt.outcome === 'rendered_yaml' && (
            <section aria-label="Rendered SealedSecret YAML">
              <pre
                className="data-cell-mono"
                style={{
                  margin: 0,
                  padding: 12,
                  borderRadius: 6,
                  border: '1px solid var(--border)',
                  background: 'var(--bg-subtle, rgba(0,0,0,0.2))',
                  overflowX: 'auto',
                  maxHeight: 280,
                  fontSize: 12,
                  whiteSpace: 'pre',
                }}
              >
                {receipt.yaml}
              </pre>
            </section>
          )}
          {advisory !== null && <div className="data-note-box">{advisory}</div>}
        </div>
      </Modal>
    );
  }

  if (transportError !== null) {
    return (
      <Modal
        title={`Seal secret · ${namespace.trim()}/${name.trim()}`}
        icon={LockSimpleIcon}
        width={520}
        onClose={handleClose}
        footer={
          <Button variant="primary" onClick={handleClose}>
            Close
          </Button>
        }
      >
        <ErrorPanel error={transportError.error} />
      </Modal>
    );
  }

  if (ready !== null) {
    const notice = restartAdvisoryText(ready.consumerApps);
    const body = (
      <div className="data-form">
        {ready.overwriting && (
          <div className="data-note-box" role="alert">
            <strong>Warning — replacing entire secret:</strong> Sealing replaces <em>all keys</em>{' '}
            in{' '}
            <span className="data-cell-mono">
              {namespace.trim()}/{name.trim()}
            </span>
            . Existing keys (
            {ready.existingKeys.length > 0 ? ready.existingKeys.join(', ') : 'existing entries'})
            not present in this submission will be dropped.
          </div>
        )}
        {notice !== null && <div className="data-note-box">{notice}</div>}
      </div>
    );
    return (
      <PlanConfirm
        view={ready.plan}
        title={ready.plan.title}
        body={body}
        confirmLabel="Seal secret"
        auth={auth}
        onClose={() => {
          setReady(null);
          if (!settled.current) onClose();
        }}
        onDone={(result) => {
          settled.current = true;
          setReady(null);
          setEntries([]);
          const executed = result as unknown as SecretSealExecuted;
          setReceipt(executed);
          if (executed.outcome === 'sealed') {
            void queryClient.invalidateQueries({ queryKey: ['live', target, 'data-secret'] });
          }
        }}
        onFailed={(error, change) => {
          settled.current = true;
          setReady(null);
          showTransportError(error, change);
        }}
      />
    );
  }

  return (
    <Modal
      title={
        initialRow ? `Re-seal secret · ${initialRow.namespace}/${initialRow.name}` : 'Seal secret'
      }
      icon={LockSimpleIcon}
      width={620}
      onClose={handleClose}
      footer={
        <>
          <Button variant="ghost" onClick={handleClose} disabled={preparing}>
            Cancel
          </Button>
          <Button variant="primary" onClick={() => void startPrepare()} disabled={preparing}>
            {preparing ? 'Preparing…' : 'Review plan'}
          </Button>
        </>
      }
    >
      <div className="data-form">
        <div className="data-note-box">
          Values are encrypted client-side with the cluster&apos;s sealed-secrets controller
          certificate (RSA-OAEP + AES-256-GCM). Plaintext values are never persisted in plans or
          returned in cluster reads.
        </div>

        {initialRow !== null && (
          <div className="data-note-box" role="note">
            <strong>Full replacement notice:</strong> Re-sealing replaces all keys in{' '}
            <span className="data-cell-mono">
              {initialRow.namespace}/{initialRow.name}
            </span>
            . Current keys:{' '}
            <span className="data-cell-mono">
              {initialRow.keys.length > 0 ? initialRow.keys.join(', ') : 'none'}
            </span>
            . Omitted keys will be removed.
          </div>
        )}

        <div className="data-form-row">
          <TextField
            label="Name"
            value={name}
            onChange={setName}
            placeholder="app-env"
            hint="DNS-1123 lowercase name"
          />
          <TextField
            label="Namespace"
            value={namespace}
            onChange={(next) => {
              setNamespace(next);
              setNamespacePrompted(false);
              setCreateNamespace(false);
            }}
            placeholder="default"
            hint="Target namespace"
          />
        </div>

        <div className="data-segment">
          <span className="eyebrow">Secret type</span>
          <fieldset
            className="data-segment-row"
            aria-label="Secret type preset"
            style={{ border: 0, padding: 0, margin: 0, flexWrap: 'wrap' }}
          >
            {SECRET_TYPE_PRESETS.map((preset) => (
              <Button
                key={preset}
                size={26}
                variant={secretType.trim() === preset ? 'primary' : 'secondary'}
                onClick={() => setSecretType(preset)}
              >
                {preset}
              </Button>
            ))}
          </fieldset>
          <TextField
            label="Secret type (--type)"
            value={secretType}
            onChange={setSecretType}
            placeholder="Opaque"
            hint="Kubernetes Secret .type field preserved inside the SealedSecret template."
          />
        </div>

        <label className="data-checkbox-row">
          <input
            type="checkbox"
            checked={stdoutOnly}
            onChange={(event) => setStdoutOnly(event.target.checked)}
          />
          <span>Render YAML only (--stdout, GitOps — do not apply to cluster)</span>
        </label>

        <div className="data-dynamic-rows">
          <div className="data-toolbar">
            <span className="eyebrow">Key / Value pairs (masked)</span>
            <Button
              size={28}
              variant="secondary"
              onClick={() => {
                const id = nextEntryId.current++;
                setEntries((prev) => [...prev, { id, key: '', value: '' }]);
              }}
            >
              <PlusIcon aria-hidden="true" />
              Add key
            </Button>
          </div>
          {entries.map((entry, idx) => (
            <div key={entry.id} className="data-kv-row">
              <TextField
                label={`Key ${idx + 1}`}
                value={entry.key}
                onChange={(nextKey) =>
                  setEntries((prev) =>
                    prev.map((item) => (item.id === entry.id ? { ...item, key: nextKey } : item)),
                  )
                }
                placeholder="DATABASE_URL"
              />
              <TextField
                label={`Value ${idx + 1}`}
                type="password"
                value={entry.value}
                onChange={(nextVal) =>
                  setEntries((prev) =>
                    prev.map((item) => (item.id === entry.id ? { ...item, value: nextVal } : item)),
                  )
                }
                placeholder="Secret value"
              />
              <Button
                size={30}
                variant="ghost"
                disabled={entries.length <= 1}
                onClick={() => setEntries((prev) => prev.filter((item) => item.id !== entry.id))}
                aria-label={`Remove key row ${idx + 1}`}
              >
                <TrashIcon aria-hidden="true" />
              </Button>
            </div>
          ))}
        </div>

        {!stdoutOnly && (namespacePrompted || createNamespace) && (
          <label className="data-checkbox-row">
            <input
              type="checkbox"
              checked={createNamespace}
              onChange={(event) => setCreateNamespace(event.target.checked)}
            />
            <span>Create missing namespace &apos;{namespace.trim()}&apos; before sealing</span>
          </label>
        )}

        {refusal !== null && <StatePanel tone="warn" title="Cannot seal secret" text={refusal} />}
      </div>
    </Modal>
  );
}

interface RemoveSecretModalProps {
  readonly target: string;
  readonly row: SealedSecretRow;
  readonly onRemoved: (executed: SecretRemoveExecuted) => void;
  readonly onClose: () => void;
}

function RemoveSecretModal({ target, row, onRemoved, onClose }: RemoveSecretModalProps) {
  const { auth } = usePlatform();
  const queryClient = useQueryClient();
  const settled = useRef(false);
  const [prepareOpId, setPrepareOpId] = useState<OpId | null>(null);
  const [refusal, setRefusal] = useState<string | null>(null);
  const [ready, setReady] = useState<{
    readonly consumerApps: readonly string[] | null;
    readonly plan: PlanView;
  } | null>(null);
  const [receipt, setReceipt] = useState<SecretRemoveExecuted | null>(null);
  const [transportError, showTransportError] = useShownFailure();

  useEffect(() => {
    let cancelled = false;
    void api
      .opStartSecretRemovePrepare({
        target,
        namespace: row.namespace,
        name: row.name,
      })
      .then((opId) => {
        if (cancelled) {
          void api.opCancel(opId);
          return;
        }
        setPrepareOpId(opId);
      })
      .catch((reason) => {
        if (!cancelled) showTransportError(uiErrorOf(reason));
      });
    return () => {
      cancelled = true;
    };
  }, [row.name, row.namespace, showTransportError, target]);

  useEffect(() => {
    if (prepareOpId === null) return;
    return attach(prepareOpId);
  }, [prepareOpId]);

  const prepareView = useOperation(prepareOpId ?? -1);

  useEffect(() => {
    if (prepareOpId === null || prepareView?.end === undefined || prepareView.end === null) return;
    const end = prepareView.end;
    const finishedOpId = prepareOpId;
    setPrepareOpId(null);
    void discard(finishedOpId);

    if (end.state === 'failed') {
      showTransportError(end.error);
      return;
    }
    if (end.outcome.status !== 'completed') {
      setRefusal('Preparation was cancelled.');
      return;
    }
    const prepared = end.outcome.result as unknown as SecretRemovePrepared;
    if (prepared.prepare === 'refused') {
      setRefusal(describeNoSecretRemove(prepared.why));
      return;
    }
    setReady({
      consumerApps: prepared.consumerApps,
      plan: prepared.plan,
    });
  }, [prepareOpId, prepareView, showTransportError]);

  const closeAfterReceipt = () => {
    if (receipt !== null) {
      onRemoved(receipt);
      return;
    }
    onClose();
  };

  if (receipt !== null) {
    const summary = describeRemoveOutcome(receipt);
    return (
      <Modal
        title={`Remove secret · ${row.namespace}/${row.name}`}
        icon={summary.ok ? CheckCircleIcon : WarningCircleIcon}
        width={480}
        onClose={closeAfterReceipt}
        footer={
          <Button variant="primary" onClick={closeAfterReceipt}>
            Done
          </Button>
        }
      >
        <StatePanel
          tone={summary.ok ? 'ok' : 'warn'}
          icon={summary.ok ? CheckCircleIcon : WarningCircleIcon}
          title={summary.ok ? 'Secret removed' : 'Removal incomplete'}
          text={summary.text}
        />
      </Modal>
    );
  }

  if (transportError !== null) {
    return (
      <Modal
        title={`Remove secret · ${row.namespace}/${row.name}`}
        icon={TrashIcon}
        width={480}
        onClose={onClose}
        footer={
          <Button variant="primary" onClick={onClose}>
            Close
          </Button>
        }
      >
        <ErrorPanel error={transportError.error} />
      </Modal>
    );
  }

  if (ready !== null) {
    const apps = ready.consumerApps;
    const body = (
      <div className="data-form">
        {apps !== null && apps.length > 0 && (
          <div className="data-note-box" role="alert">
            <WarningCircleIcon aria-hidden="true" /> <strong>Warning:</strong> Consuming
            applications reference this secret:{' '}
            <span className="data-cell-mono">{apps.join(', ')}</span>.
          </div>
        )}
        {apps === null && (
          <div className="data-note-box">
            Could not inspect Application consumers before deletion; verify no active deployment
            still depends on <span className="data-cell-mono">{row.name}</span>.
          </div>
        )}
      </div>
    );
    return (
      <PlanConfirm
        view={ready.plan}
        title={ready.plan.title}
        body={body}
        confirmLabel="Remove secret"
        requireText={row.name}
        auth={auth}
        onClose={() => {
          setReady(null);
          if (!settled.current) onClose();
        }}
        onDone={(result) => {
          settled.current = true;
          setReady(null);
          const executed = result as unknown as SecretRemoveExecuted;
          setReceipt(executed);
          if (executed.outcome === 'removed' || executed.outcome === 'already_gone') {
            void queryClient.invalidateQueries({ queryKey: ['live', target, 'data-secret'] });
          }
        }}
        onFailed={(error, change) => {
          settled.current = true;
          setReady(null);
          showTransportError(error, change);
        }}
      />
    );
  }

  return (
    <Modal
      title={`Remove secret · ${row.namespace}/${row.name}`}
      icon={TrashIcon}
      width={480}
      onClose={onClose}
      footer={
        <Button variant="ghost" onClick={onClose}>
          Close
        </Button>
      }
    >
      <div className="data-form">
        {refusal !== null ? (
          <StatePanel tone="warn" title="Cannot remove secret" text={refusal} />
        ) : (
          <StatePanel tone="neutral" spin title="Checking secret consumers…" />
        )}
      </div>
    </Modal>
  );
}

export function SecretsTab({ facts, tabs, onCountChange }: SecretsTabProps) {
  const [namespaceScope, setNamespaceScope] = useState<string | null>(null);
  const query = useDataSecretListRead({
    target: facts.target,
    namespace: namespaceScope,
    nextReadId: facts.owner.nextReadId,
    readCancel: facts.owner.readApi.readCancel,
    onCancelError: facts.owner.onCancelError,
    refresh: facts.refresh,
    live: facts.live,
    visibility: facts.visibility,
    pauseHidden: facts.pauseHidden,
    dataSecretList: api.dataSecretList,
  });
  const [search, setSearch] = useState('');
  const [sort, setSort] = useState<SortState>({ column: 'name', direction: 'ascending' });
  const [sealTarget, setSealTarget] = useState<{ open: boolean; initial: SealedSecretRow | null }>({
    open: false,
    initial: null,
  });
  const [removing, setRemoving] = useState<SealedSecretRow | null>(null);
  const [receipt, setReceipt] = useState<{
    readonly text: string;
    readonly advisory: string | null;
  } | null>(null);

  const primaryAction = (
    <Button
      variant="primary"
      size={30}
      onClick={() => setSealTarget({ open: true, initial: null })}
      disabled={facts.blocked}
    >
      <LockSimpleIcon aria-hidden="true" />
      Seal secret
    </Button>
  );

  const chrome = useDataReadChrome<SealedSecretRow[]>(query, facts, primaryAction);
  const read = dataReadView(query, facts.owner);

  useEffect(() => {
    const reached = query.data?.reach.status === 'reached' ? query.data.report : undefined;
    if (reached !== undefined && reached !== null) {
      onCountChange(reached.length);
    }
  }, [onCountChange, query.data]);

  const columns: DataColumn<SealedSecretRow>[] = useMemo(
    () => [
      {
        id: 'name',
        header: 'Name',
        width: '18%',
        sortValue: (row) => row.name,
        title: (row) => `${row.namespace}/${row.name}`,
        cell: (row) => <span className="data-cell-mono data-cell-truncate">{row.name}</span>,
      },
      {
        id: 'namespace',
        header: 'Namespace',
        width: '12%',
        sortValue: (row) => row.namespace,
        title: (row) => row.namespace,
        cell: (row) => <span className="data-cell-mono data-cell-truncate">{row.namespace}</span>,
      },
      {
        id: 'keys',
        header: 'Keys',
        sortValue: (row) => row.keys.length,
        title: (row) => (row.keys.length > 0 ? row.keys.join(', ') : undefined),
        cell: (row) => (
          <div className="data-chips">
            {row.keys.length === 0 ? (
              <span>0 keys</span>
            ) : (
              row.keys.map((key) => (
                <span key={key} className="chip data-cell-mono" title={key}>
                  <span className="data-chip-text">{key}</span>
                </span>
              ))
            )}
          </div>
        ),
      },
      {
        id: 'consumers',
        header: 'Consuming apps',
        title: (row) =>
          row.consumerApps !== null && row.consumerApps.length > 0
            ? row.consumerApps.join(', ')
            : undefined,
        cell: (row) => {
          if (row.consumerApps === null) {
            return (
              <Badge count={1} tone="warn" label="consumer lookup unavailable for this secret" />
            );
          }
          if (row.consumerApps.length === 0) {
            return <span>None</span>;
          }
          return (
            <div className="data-chips">
              {row.consumerApps.map((app) => (
                <span key={app} className="chip" title={app}>
                  <span className="data-chip-text">{app}</span>
                </span>
              ))}
            </div>
          );
        },
      },
      {
        id: 'sealed',
        header: 'Sealed',
        width: '175px',
        sortValue: (row) => formatLocalTimestamp(row.sealedAt)?.epochMs ?? null,
        title: (row) => {
          const ts = formatLocalTimestamp(row.sealedAt);
          const actor = row.sealedBy !== null ? `by ${row.sealedBy}` : null;
          const full = [ts?.title, actor].filter(Boolean).join(' · ');
          return full.length > 0 ? full : undefined;
        },
        cell: (row) => {
          const ts = formatLocalTimestamp(row.sealedAt);
          if (ts === null && row.sealedBy === null) return <span>—</span>;
          return (
            <div className="data-timestamp-cell">
              <span className="data-timestamp-main">
                {ts !== null ? ts.display : `by ${row.sealedBy}`}
              </span>
              {ts !== null && row.sealedBy !== null && (
                <span className="data-timestamp-sub">by {row.sealedBy}</span>
              )}
            </div>
          );
        },
      },
      {
        id: 'actions',
        header: 'Actions',
        headerHidden: true,
        align: 'end',
        width: '172px',
        cell: (row) => (
          <div className="data-row-actions">
            <Button
              size={26}
              variant="secondary"
              onClick={() => setSealTarget({ open: true, initial: row })}
            >
              Re-seal
            </Button>
            <Button size={26} variant="danger" onClick={() => setRemoving(row)}>
              Remove
            </Button>
          </div>
        ),
      },
    ],
    [],
  );

  return (
    <DataPageFrame target={facts.target} controls={chrome.controls} tabs={tabs}>
      <DataNamespaceScopeBar namespace={namespaceScope} onChangeNamespace={setNamespaceScope} />
      <DataReadGate
        read={read}
        target={facts.target}
        lastContact={chrome.lastReadAt}
        now={facts.now}
        actions={chrome.actions}
        loadingTitle="Loading sealed secrets"
      >
        {(report) => {
          const q = search.trim().toLowerCase();
          const filtered =
            q.length === 0
              ? report
              : report.filter((row) => {
                  const haystack = [
                    row.name,
                    row.namespace,
                    ...row.keys,
                    ...(row.consumerApps ?? []),
                  ]
                    .join(' ')
                    .toLowerCase();
                  return haystack.includes(q);
                });
          const sorted = sortRows(filtered, columns, sort);
          return (
            <div className="data-page">
              {receipt !== null && (
                <div className="data-note-box" role="status">
                  <div>
                    <strong>{receipt.text}</strong>
                  </div>
                  {receipt.advisory !== null && <div>{receipt.advisory}</div>}
                  <div style={{ marginTop: 6 }}>
                    <Button size={26} variant="ghost" onClick={() => setReceipt(null)}>
                      Dismiss
                    </Button>
                  </div>
                </div>
              )}

              <div className="data-toolbar">
                <div className="data-search">
                  <MagnifyingGlassIcon className="data-search-icon" aria-hidden="true" />
                  <input
                    type="search"
                    className="data-search-input"
                    placeholder="Filter by secret, namespace, key, or app…"
                    value={search}
                    onChange={(event) => setSearch(event.target.value)}
                    aria-label="Filter sealed secrets"
                  />
                </div>
              </div>

              <DataTable
                label={`Sealed secrets on ${facts.target}`}
                columns={columns}
                rows={sorted}
                rowKey={(row) => `${row.namespace}/${row.name}`}
                sort={sort}
                onSort={setSort}
                empty={
                  <StatePanel
                    tone="neutral"
                    title={report.length === 0 ? 'No sealed secrets' : 'No matching secrets'}
                    text={
                      report.length === 0
                        ? 'Seal application secrets client-side with the controller public key.'
                        : 'Try clearing the search filter or seal a new secret.'
                    }
                  />
                }
              />
            </div>
          );
        }}
      </DataReadGate>

      {sealTarget.open && (
        <SealSecretModal
          target={facts.target}
          initialRow={sealTarget.initial}
          onSealed={(executed) => {
            setSealTarget({ open: false, initial: null });
            if (executed.outcome === 'sealed') {
              setReceipt({
                text: describeSealOutcome(executed).text,
                advisory: restartAdvisoryText(executed.consumerApps),
              });
            }
          }}
          onClose={() => setSealTarget({ open: false, initial: null })}
        />
      )}

      {removing !== null && (
        <RemoveSecretModal
          target={facts.target}
          row={removing}
          onRemoved={(executed) => {
            setRemoving(null);
            setReceipt({
              text: describeRemoveOutcome(executed).text,
              advisory: null,
            });
          }}
          onClose={() => setRemoving(null)}
        />
      )}
    </DataPageFrame>
  );
}
