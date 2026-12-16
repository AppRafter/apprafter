// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// SourceCredentials tab (`repo creds list/show/add/rotate/remove` — D.8d / WI-1197).
import { useQueryClient } from '@tanstack/react-query';
import { type ReactNode, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { Button } from '../../components/Button';
import { type DataColumn, DataTable, type SortState, sortRows } from '../../components/DataTable';
import { ErrorPanel } from '../../components/ErrorPanel';
import {
  ArrowsClockwiseIcon,
  CheckCircleIcon,
  KeyIcon,
  MagnifyingGlassIcon,
  PlusIcon,
  TrashIcon,
  WarningCircleIcon,
} from '../../components/icons';
import { KeyValueGrid } from '../../components/KeyValueGrid';
import { Modal } from '../../components/Modal';
import { PlanConfirm } from '../../components/PlanConfirm';
import { StatePanel } from '../../components/StatePanel';
import { TextField } from '../../components/TextField';
import * as api from '../../ipc/api';
import { uiErrorOf } from '../../ipc/api';
import type { NamedSourceCredential } from '../../ipc/generated/NamedSourceCredential';
import type { NoRepoCredsAdd } from '../../ipc/generated/NoRepoCredsAdd';
import type { NoRepoCredsRemove } from '../../ipc/generated/NoRepoCredsRemove';
import type { NoRepoCredsRotate } from '../../ipc/generated/NoRepoCredsRotate';
import type { OpId } from '../../ipc/generated/OpId';
import type { PlanView } from '../../ipc/generated/PlanView';
import type { RepoCredsAddExecuted } from '../../ipc/generated/RepoCredsAddExecuted';
import type { RepoCredsAddPrepared } from '../../ipc/generated/RepoCredsAddPrepared';
import type { RepoCredsRemoveExecuted } from '../../ipc/generated/RepoCredsRemoveExecuted';
import type { RepoCredsRemovePrepared } from '../../ipc/generated/RepoCredsRemovePrepared';
import type { RepoCredsRotateExecuted } from '../../ipc/generated/RepoCredsRotateExecuted';
import type { RepoCredsRotatePrepared } from '../../ipc/generated/RepoCredsRotatePrepared';
import type { SourceCredentialDetail } from '../../ipc/generated/SourceCredentialDetail';
import type { SourceCredentialRow } from '../../ipc/generated/SourceCredentialRow';
import { attach, discard, useOperation } from '../../ipc/operations';
import { useDataRepoCredsListRead, useDataRepoCredsShowRead } from '../../state/data';
import { usePlatform } from '../../state/platform';
import { useShownFailure } from '../../state/shownFailure';
import {
  DataPageFrame,
  DataReadGate,
  type DataSectionFacts,
  dataReadView,
  useDataReadChrome,
} from './dataReadChrome';

export interface SourceCredentialsTabProps {
  readonly facts: DataSectionFacts;
  readonly tabs: ReactNode;
  readonly onCountChange: (count: number) => void;
}

function previewRegistryInference(rawPrefix: string): string | null {
  const trimmed = rawPrefix.trim();
  if (trimmed.length === 0) return null;
  const schemeIdx = trimmed.indexOf('://');
  const noScheme = schemeIdx >= 0 ? trimmed.slice(schemeIdx + 3) : trimmed;
  const normalized = `${noScheme.replace(/\/+$/, '')}/`;
  if (!normalized.startsWith('github.com/')) return null;
  const org = normalized.slice('github.com/'.length).split('/')[0];
  if (!org) return null;
  return `ghcr.io/${org.toLowerCase()}/`;
}

function describeNoAdd(why: NoRepoCredsAdd): string {
  switch (why.why) {
    case 'invalid_name':
    case 'invalid_url_prefix':
    case 'unsupported_auth_type':
    case 'invalid_token_format':
      return why.message;
    case 'empty_username':
      return 'Username cannot be empty.';
    case 'empty_token':
      return 'Token cannot be empty.';
    case 'already_exists':
      return `SourceCredential '${why.name}' already exists in apprafter-system. Use Rotate to replace its token or Remove first.`;
  }
}

function describeNoRotate(why: NoRepoCredsRotate): string {
  switch (why.why) {
    case 'missing':
      return `SourceCredential '${why.name}' was not found in apprafter-system.`;
    case 'unsupported_auth_type':
    case 'invalid_token_format':
      return why.message;
    case 'empty_token':
      return 'Token cannot be empty.';
  }
}

function describeNoRemove(why: NoRepoCredsRemove): string {
  switch (why.why) {
    case 'missing':
      return `SourceCredential '${why.name}' was not found in apprafter-system.`;
    case 'in_use':
      return `SourceCredential '${why.name}' is used by Argo CD Application(s): ${why.dependentApps.join(', ')}. Re-point them or force removal below.`;
    case 'unholdable_identity':
      return `SourceCredential '${why.name}' lacks UID/resourceVersion metadata needed for safe conditional deletion.`;
  }
}

function describeAddOutcome(out: RepoCredsAddExecuted): {
  readonly ok: boolean;
  readonly text: string;
} {
  switch (out.outcome) {
    case 'added': {
      const reg =
        out.registryHost !== null
          ? ` Inferred registry host: ${out.registryHost}.`
          : ' Git-only credential.';
      return {
        ok: true,
        text: `Added SourceCredential '${out.name}' for ${out.gitPrefix}.${reg} The operator derives the Argo repo-cred and pull-secret on next reconcile.`,
      };
    }
    case 'already_exists':
      return { ok: false, text: `SourceCredential '${out.name}' already exists.` };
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
      return { ok: false, text: 'Outcome unknown because cluster confirmation did not arrive.' };
    case 'wrong_target':
      return {
        ok: false,
        text: `Target switched from '${out.carried}' to '${out.expected}'. Re-review before applying.`,
      };
  }
}

function describeRotateOutcome(out: RepoCredsRotateExecuted): {
  readonly ok: boolean;
  readonly text: string;
} {
  switch (out.outcome) {
    case 'rotated':
      return {
        ok: true,
        text: `Re-sealed material for SourceCredential '${out.name}'. The operator re-derives the Argo repo-cred and pull-secret on its next reconcile.`,
      };
    case 'missing':
      return { ok: false, text: `SourceCredential '${out.name}' was no longer found.` };
    case 'refused':
      return { ok: false, text: `Cluster refused rotation (${out.kind}).` };
    case 'cert_unavailable':
      return {
        ok: false,
        text: `Sealed-secrets controller certificate unavailable (${out.kind}).`,
      };
    case 'invalid_controller_cert':
      return { ok: false, text: 'Sealed-secrets controller returned an invalid certificate.' };
    case 'unknown':
      return { ok: false, text: 'Rotation outcome unknown; check cluster status.' };
    case 'wrong_target':
      return {
        ok: false,
        text: `Target switched from '${out.carried}' to '${out.expected}'.`,
      };
  }
}

function describeRemoveOutcome(out: RepoCredsRemoveExecuted): {
  readonly ok: boolean;
  readonly text: string;
} {
  switch (out.outcome) {
    case 'removed':
      return { ok: true, text: `Removed SourceCredential '${out.name}' and its sealed material.` };
    case 'already_gone':
      return { ok: true, text: `SourceCredential '${out.name}' was already gone.` };
    case 'conflict':
      return {
        ok: false,
        text: `SourceCredential '${out.name}' changed since review; re-review before removing.`,
      };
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

interface CredDetailPanelProps {
  readonly facts: DataSectionFacts;
  readonly name: string;
  readonly onRotate: (name: string) => void;
  readonly onRemove: (name: string) => void;
  readonly onClose: () => void;
}

function CredDetailPanel({ facts, name, onRotate, onRemove, onClose }: CredDetailPanelProps) {
  const detailQuery = useDataRepoCredsShowRead({
    target: facts.target,
    name,
    nextReadId: facts.owner.nextReadId,
    readCancel: facts.owner.readApi.readCancel,
    onCancelError: facts.owner.onCancelError,
    refresh: facts.refresh,
    live: facts.live,
    visibility: facts.visibility,
    pauseHidden: facts.pauseHidden,
    dataRepoCredsShow: api.dataRepoCredsShow,
  });

  const envelope = detailQuery.data;
  const reached: NamedSourceCredential | null =
    envelope !== undefined && envelope.reach.status === 'reached' ? envelope.report : null;

  const renderDetail = (detail: SourceCredentialDetail) => (
    <>
      <KeyValueGrid
        label={`SourceCredential ${detail.namespace}/${detail.name} details`}
        columns={2}
        items={[
          {
            key: 'prefixes',
            label: 'Repo prefixes',
            value: detail.repoPrefixes.length > 0 ? detail.repoPrefixes.join(', ') : '—',
            title: detail.repoPrefixes.length > 0 ? detail.repoPrefixes.join(', ') : undefined,
            mono: true,
          },
          {
            key: 'hosts',
            label: 'Registry hosts',
            value:
              detail.registryHosts.length > 0 ? detail.registryHosts.join(', ') : '— (git-only)',
            title: detail.registryHosts.length > 0 ? detail.registryHosts.join(', ') : undefined,
            mono: true,
          },
          {
            key: 'status',
            label: 'Status',
            value: detail.status,
            title: detail.status,
            mono: true,
          },
          {
            key: 'auth',
            label: 'Auth / Username',
            value: `${detail.authType ?? 'pat'} · ${detail.username ?? 'git'}`,
            title: `${detail.authType ?? 'pat'} · ${detail.username ?? 'git'}`,
            mono: true,
          },
          {
            key: 'material',
            label: 'Material',
            value: `${detail.materialRef} · sealed — unreadable from desktop`,
            title: `${detail.materialRef} · sealed — unreadable from desktop`,
            mono: true,
          },
        ]}
      />
      {detail.conditions.length > 0 && (
        <div className="data-note-box">
          <strong>Conditions:</strong>
          <ul>
            {detail.conditions.map((cond) => (
              <li key={cond.kind} className="data-cell-mono">
                {cond.kind}={cond.status}
                {cond.reason ? ` (${cond.reason})` : ''}
                {cond.message ? ` — ${cond.message}` : ''}
              </li>
            ))}
          </ul>
        </div>
      )}
    </>
  );

  return (
    <section className="data-detail-card" aria-label={`SourceCredential ${facts.target}/${name}`}>
      <div className="data-detail-head">
        <div className="data-detail-title">
          <KeyIcon aria-hidden="true" />
          <span className="data-cell-mono">apprafter-system/{name}</span>
        </div>
        <div className="data-row-actions">
          <Button size={28} variant="secondary" onClick={() => onRotate(name)}>
            Rotate token
          </Button>
          <Button size={28} variant="danger" onClick={() => onRemove(name)}>
            Remove
          </Button>
          <Button size={28} variant="ghost" onClick={onClose}>
            Close
          </Button>
        </div>
      </div>
      {detailQuery.isPending ? (
        <StatePanel tone="neutral" spin title="Loading credential status…" />
      ) : reached === null ? (
        <StatePanel
          tone="warn"
          title="Could not read SourceCredential detail"
          text="Cluster did not return reach confirmation for this credential."
        />
      ) : reached.credential === 'missing' ? (
        <StatePanel
          tone="warn"
          title="Credential no longer present"
          text={`SourceCredential 'apprafter-system/${name}' was not found on the cluster.`}
        />
      ) : (
        renderDetail(reached.detail)
      )}
    </section>
  );
}

interface AddCredModalProps {
  readonly target: string;
  readonly onAdded: (executed: RepoCredsAddExecuted) => void;
  readonly onClose: () => void;
}

function AddCredModal({ target, onAdded, onClose }: AddCredModalProps) {
  const { auth } = usePlatform();
  const queryClient = useQueryClient();
  const settled = useRef(false);
  const [name, setName] = useState('');
  const [urlPrefix, setUrlPrefix] = useState('https://github.com/');
  const [authType, setAuthType] = useState<'pat' | 'basic'>('pat');
  const [username, setUsername] = useState('git');
  const [token, setToken] = useState('');
  const [skipValidation, setSkipValidation] = useState(false);
  const [prepareOpId, setPrepareOpId] = useState<OpId | null>(null);
  const [preparing, setPreparing] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const [ready, setReady] = useState<{
    readonly gitPrefix: string;
    readonly inferredRegistryHost: string | null;
    readonly plan: PlanView;
  } | null>(null);
  const [receipt, setReceipt] = useState<RepoCredsAddExecuted | null>(null);
  const [transportError, showTransportError] = useShownFailure();

  const inferredPreview = previewRegistryInference(urlPrefix);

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
      setRefusal('Preparation was cancelled.');
      return;
    }
    const prepared = end.outcome.result as unknown as RepoCredsAddPrepared;
    if (prepared.prepare === 'refused') {
      setRefusal(describeNoAdd(prepared.why));
      return;
    }
    setReady({
      gitPrefix: prepared.gitPrefix,
      inferredRegistryHost: prepared.inferredRegistryHost,
      plan: prepared.plan,
    });
  }, [prepareOpId, prepareView, showTransportError]);

  const handleClose = useCallback(() => {
    setToken('');
    if (prepareOpId !== null) {
      void api.opCancel(prepareOpId);
      setPrepareOpId(null);
    }
    if (receipt !== null && receipt.outcome === 'added') {
      onAdded(receipt);
      return;
    }
    onClose();
  }, [onAdded, onClose, prepareOpId, receipt]);

  const startPrepare = async () => {
    showTransportError(null);
    setRefusal(null);
    setPreparing(true);
    try {
      const opId = await api.opStartRepoCredsAddPrepare(
        {
          target,
          name,
          urlPrefix,
          authType,
          username,
          skipValidation,
        },
        token,
      );
      setPrepareOpId(opId);
    } catch (reason) {
      setPreparing(false);
      showTransportError(uiErrorOf(reason));
    }
  };

  if (receipt !== null) {
    const summary = describeAddOutcome(receipt);
    return (
      <Modal
        title={`Add source credential · ${name.trim()}`}
        icon={summary.ok ? CheckCircleIcon : WarningCircleIcon}
        width={520}
        onClose={handleClose}
        footer={
          <Button variant="primary" onClick={handleClose}>
            Done
          </Button>
        }
      >
        <StatePanel
          tone={summary.ok ? 'ok' : 'warn'}
          icon={summary.ok ? CheckCircleIcon : WarningCircleIcon}
          title={summary.ok ? 'Source credential added' : 'Add incomplete'}
          text={summary.text}
        />
      </Modal>
    );
  }

  if (transportError !== null) {
    return (
      <Modal
        title={`Add source credential · ${name.trim()}`}
        icon={KeyIcon}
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
    const body = (
      <div className="data-note-box">
        <div>
          Git prefix: <span className="data-cell-mono">{ready.gitPrefix}</span>
        </div>
        <div>
          Registry host:{' '}
          <span className="data-cell-mono">
            {ready.inferredRegistryHost !== null
              ? `${ready.inferredRegistryHost} (inferred from github.com)`
              : 'None (git-only credential)'}
          </span>
        </div>
      </div>
    );
    return (
      <PlanConfirm
        view={ready.plan}
        title={ready.plan.title}
        body={body}
        confirmLabel="Add credential"
        auth={auth}
        onClose={() => {
          setReady(null);
          if (!settled.current) onClose();
        }}
        onDone={(result) => {
          settled.current = true;
          setReady(null);
          setToken('');
          const executed = result as unknown as RepoCredsAddExecuted;
          setReceipt(executed);
          if (executed.outcome === 'added') {
            void queryClient.invalidateQueries({ queryKey: ['live', target, 'data-repo-creds'] });
          }
        }}
        onFailed={(error, change) => {
          settled.current = true;
          setReady(null);
          setToken('');
          showTransportError(error, change);
        }}
      />
    );
  }

  return (
    <Modal
      title="Add source credential"
      icon={KeyIcon}
      width={560}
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
        <div className="data-form-row">
          <TextField
            label="Name"
            value={name}
            onChange={setName}
            placeholder="gh-acme"
            hint="DNS-1123 name in apprafter-system"
          />
          <TextField
            label="Username"
            value={username}
            onChange={setUsername}
            placeholder="git"
            hint="Git HTTP username (default: git)"
          />
        </div>

        <TextField
          label="Repository URL prefix"
          value={urlPrefix}
          onChange={setUrlPrefix}
          placeholder="https://github.com/myorg"
          hint="Repositories matching this URL prefix reuse this credential"
        />

        <div className="data-note-box">
          {inferredPreview !== null ? (
            <>
              Inferred registry host: <span className="data-cell-mono">{inferredPreview}</span>{' '}
              (lower-cased GHCR pull secret derived automatically).
            </>
          ) : (
            'Registry inference: Git-only credential (pass a github.com/<org> URL prefix to infer ghcr.io/<org>/).'
          )}
        </div>

        <div className="data-segment">
          <span className="eyebrow">Authentication type</span>
          <fieldset
            className="data-segment-row"
            style={{ border: 0, margin: 0, padding: 0 }}
            aria-label="Authentication type"
          >
            <Button
              size={28}
              variant={authType === 'pat' ? 'primary' : 'secondary'}
              onClick={() => setAuthType('pat')}
            >
              pat
            </Button>
            <Button
              size={28}
              variant={authType === 'basic' ? 'primary' : 'secondary'}
              onClick={() => setAuthType('basic')}
            >
              basic
            </Button>
          </fieldset>
        </div>

        <TextField
          label="Token / password"
          type="password"
          value={token}
          onChange={setToken}
          placeholder="ghp_… / github_pat_… / glpat-…"
          hint="Sealed client-side with the controller RSA public cert"
        />

        <label className="data-checkbox-row">
          <input
            type="checkbox"
            checked={skipValidation}
            onChange={(event) => setSkipValidation(event.target.checked)}
          />
          <span>Skip token format validation</span>
        </label>

        {refusal !== null && (
          <StatePanel tone="warn" title="Cannot add credential" text={refusal} />
        )}
      </div>
    </Modal>
  );
}

interface RotateCredModalProps {
  readonly target: string;
  readonly credName: string;
  readonly onRotated: (executed: RepoCredsRotateExecuted) => void;
  readonly onClose: () => void;
}

function RotateCredModal({ target, credName, onRotated, onClose }: RotateCredModalProps) {
  const { auth } = usePlatform();
  const queryClient = useQueryClient();
  const settled = useRef(false);
  const [token, setToken] = useState('');
  const [skipValidation, setSkipValidation] = useState(false);
  const [prepareOpId, setPrepareOpId] = useState<OpId | null>(null);
  const [preparing, setPreparing] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const [plan, setPlan] = useState<PlanView | null>(null);
  const [receipt, setReceipt] = useState<RepoCredsRotateExecuted | null>(null);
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
      setRefusal('Preparation was cancelled.');
      return;
    }
    const prepared = end.outcome.result as unknown as RepoCredsRotatePrepared;
    if (prepared.prepare === 'refused') {
      setRefusal(describeNoRotate(prepared.why));
      return;
    }
    setPlan(prepared.plan);
  }, [prepareOpId, prepareView, showTransportError]);

  const handleClose = useCallback(() => {
    setToken('');
    if (prepareOpId !== null) {
      void api.opCancel(prepareOpId);
      setPrepareOpId(null);
    }
    if (receipt !== null && receipt.outcome === 'rotated') {
      onRotated(receipt);
      return;
    }
    onClose();
  }, [onClose, onRotated, prepareOpId, receipt]);

  const startPrepare = async () => {
    showTransportError(null);
    setRefusal(null);
    setPreparing(true);
    try {
      const opId = await api.opStartRepoCredsRotatePrepare(
        {
          target,
          name: credName,
          skipValidation,
        },
        token,
      );
      setPrepareOpId(opId);
    } catch (reason) {
      setPreparing(false);
      showTransportError(uiErrorOf(reason));
    }
  };

  if (receipt !== null) {
    const summary = describeRotateOutcome(receipt);
    return (
      <Modal
        title={`Rotate source credential · ${credName}`}
        icon={summary.ok ? CheckCircleIcon : WarningCircleIcon}
        width={500}
        onClose={handleClose}
        footer={
          <Button variant="primary" onClick={handleClose}>
            Done
          </Button>
        }
      >
        <StatePanel
          tone={summary.ok ? 'ok' : 'warn'}
          icon={summary.ok ? CheckCircleIcon : WarningCircleIcon}
          title={summary.ok ? 'Credential material rotated' : 'Rotation incomplete'}
          text={summary.text}
        />
      </Modal>
    );
  }

  if (transportError !== null) {
    return (
      <Modal
        title={`Rotate source credential · ${credName}`}
        icon={ArrowsClockwiseIcon}
        width={500}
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

  if (plan !== null) {
    return (
      <PlanConfirm
        view={plan}
        title={plan.title}
        confirmLabel="Rotate token"
        auth={auth}
        onClose={() => {
          setPlan(null);
          if (!settled.current) onClose();
        }}
        onDone={(result) => {
          settled.current = true;
          setPlan(null);
          setToken('');
          const executed = result as unknown as RepoCredsRotateExecuted;
          setReceipt(executed);
          if (executed.outcome === 'rotated') {
            void queryClient.invalidateQueries({ queryKey: ['live', target, 'data-repo-creds'] });
            void queryClient.invalidateQueries({
              queryKey: ['live', target, 'data-repo-creds-detail', credName],
            });
          }
        }}
        onFailed={(error, change) => {
          settled.current = true;
          setPlan(null);
          setToken('');
          showTransportError(error, change);
        }}
      />
    );
  }

  return (
    <Modal
      title={`Rotate token · ${credName}`}
      icon={ArrowsClockwiseIcon}
      width={500}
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
          Re-seals <span className="data-cell-mono">srccred-{credName}-material</span> in{' '}
          <span className="data-cell-mono">apprafter-system</span>. The operator re-derives derived
          secrets on its next reconcile.
        </div>

        <TextField
          label="New token / password"
          type="password"
          value={token}
          onChange={setToken}
          placeholder="New credential token"
        />

        <label className="data-checkbox-row">
          <input
            type="checkbox"
            checked={skipValidation}
            onChange={(event) => setSkipValidation(event.target.checked)}
          />
          <span>Skip token format validation</span>
        </label>

        {refusal !== null && <StatePanel tone="warn" title="Cannot rotate token" text={refusal} />}
      </div>
    </Modal>
  );
}

interface RemoveCredModalProps {
  readonly target: string;
  readonly credName: string;
  readonly onRemoved: (executed: RepoCredsRemoveExecuted) => void;
  readonly onClose: () => void;
}

function RemoveCredModal({ target, credName, onRemoved, onClose }: RemoveCredModalProps) {
  const { auth } = usePlatform();
  const queryClient = useQueryClient();
  const settled = useRef(false);
  const [force, setForce] = useState(false);
  const [prepareOpId, setPrepareOpId] = useState<OpId | null>(null);
  const [refusal, setRefusal] = useState<NoRepoCredsRemove | null>(null);
  const [plan, setPlan] = useState<PlanView | null>(null);
  const [receipt, setReceipt] = useState<RepoCredsRemoveExecuted | null>(null);
  const [transportError, showTransportError] = useShownFailure();

  useEffect(() => {
    let cancelled = false;
    setRefusal(null);
    void api
      .opStartRepoCredsRemovePrepare({ target, name: credName, force })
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
  }, [credName, force, showTransportError, target]);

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
      return;
    }
    const prepared = end.outcome.result as unknown as RepoCredsRemovePrepared;
    if (prepared.prepare === 'refused') {
      setRefusal(prepared.why);
      return;
    }
    setPlan(prepared.plan);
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
        title={`Remove source credential · ${credName}`}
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
          title={summary.ok ? 'Credential removed' : 'Removal incomplete'}
          text={summary.text}
        />
      </Modal>
    );
  }

  if (transportError !== null) {
    return (
      <Modal
        title={`Remove source credential · ${credName}`}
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

  if (plan !== null) {
    return (
      <PlanConfirm
        view={plan}
        title={plan.title}
        confirmLabel="Remove credential"
        requireText={credName}
        auth={auth}
        onClose={() => {
          setPlan(null);
          if (!settled.current) onClose();
        }}
        onDone={(result) => {
          settled.current = true;
          setPlan(null);
          const executed = result as unknown as RepoCredsRemoveExecuted;
          setReceipt(executed);
          if (executed.outcome === 'removed' || executed.outcome === 'already_gone') {
            void queryClient.invalidateQueries({ queryKey: ['live', target, 'data-repo-creds'] });
          }
        }}
        onFailed={(error, change) => {
          settled.current = true;
          setPlan(null);
          showTransportError(error, change);
        }}
      />
    );
  }

  return (
    <Modal
      title={`Remove source credential · ${credName}`}
      icon={TrashIcon}
      width={500}
      onClose={onClose}
      footer={
        <>
          <Button variant="ghost" onClick={onClose}>
            Close
          </Button>
          {refusal?.why === 'in_use' && (
            <Button variant="danger" onClick={() => setForce(true)}>
              Force remove despite dependent applications
            </Button>
          )}
        </>
      }
    >
      <div className="data-form">
        {refusal !== null ? (
          <StatePanel
            tone="warn"
            title="Cannot remove credential"
            text={describeNoRemove(refusal)}
          />
        ) : (
          <StatePanel tone="neutral" spin title="Checking dependent Argo CD applications…" />
        )}
      </div>
    </Modal>
  );
}

export function SourceCredentialsTab({ facts, tabs, onCountChange }: SourceCredentialsTabProps) {
  const query = useDataRepoCredsListRead({
    target: facts.target,
    nextReadId: facts.owner.nextReadId,
    readCancel: facts.owner.readApi.readCancel,
    onCancelError: facts.owner.onCancelError,
    refresh: facts.refresh,
    live: facts.live,
    visibility: facts.visibility,
    pauseHidden: facts.pauseHidden,
    dataRepoCredsList: api.dataRepoCredsList,
  });
  const [search, setSearch] = useState('');
  const [sort, setSort] = useState<SortState>({ column: 'name', direction: 'ascending' });
  const [selectedName, setSelectedName] = useState<string | null>(null);
  const [adding, setAdding] = useState(false);
  const [rotating, setRotating] = useState<string | null>(null);
  const [removing, setRemoving] = useState<string | null>(null);
  const [receiptText, setReceiptText] = useState<string | null>(null);

  const primaryAction = (
    <Button variant="primary" size={30} onClick={() => setAdding(true)} disabled={facts.blocked}>
      <PlusIcon aria-hidden="true" />
      Add credential
    </Button>
  );

  const chrome = useDataReadChrome<SourceCredentialRow[]>(query, facts, primaryAction);
  const read = dataReadView(query, facts.owner);

  useEffect(() => {
    const reached = query.data?.reach.status === 'reached' ? query.data.report : undefined;
    if (reached !== undefined && reached !== null) {
      onCountChange(reached.length);
    }
  }, [onCountChange, query.data]);

  const columns: DataColumn<SourceCredentialRow>[] = useMemo(
    () => [
      {
        id: 'name',
        header: 'Name',
        width: '18%',
        sortValue: (row) => row.name,
        title: (row) => `${row.namespace}/${row.name}`,
        cell: (row) => (
          <button
            type="button"
            className="data-name-button"
            title={`${row.namespace}/${row.name}`}
            onClick={() => setSelectedName(row.name)}
          >
            {row.name}
          </button>
        ),
      },
      {
        id: 'prefixes',
        header: 'Repo prefixes',
        title: (row) => (row.repoPrefixes.length > 0 ? row.repoPrefixes.join(', ') : undefined),
        cell: (row) =>
          row.repoPrefixes.length === 0 ? (
            <span>—</span>
          ) : (
            <div className="data-chips">
              {row.repoPrefixes.map((p) => (
                <span key={p} className="chip data-cell-mono" title={p}>
                  <span className="data-chip-text">{p}</span>
                </span>
              ))}
            </div>
          ),
      },
      {
        id: 'hosts',
        header: 'Registry hosts',
        title: (row) => (row.registryHosts.length > 0 ? row.registryHosts.join(', ') : undefined),
        cell: (row) =>
          row.registryHosts.length === 0 ? (
            <span>—</span>
          ) : (
            <div className="data-chips">
              {row.registryHosts.map((h) => (
                <span key={h} className="chip data-cell-mono" title={h}>
                  <span className="data-chip-text">{h}</span>
                </span>
              ))}
            </div>
          ),
      },
      {
        id: 'status',
        header: 'Status',
        width: '110px',
        sortValue: (row) => row.status,
        title: (row) => row.status,
        cell: (row) => <span className="data-cell-mono data-cell-truncate">{row.status}</span>,
      },
      {
        id: 'actions',
        header: 'Actions',
        headerHidden: true,
        align: 'end',
        width: '164px',
        cell: (row) => (
          <div className="data-row-actions">
            <Button size={26} variant="secondary" onClick={() => setRotating(row.name)}>
              Rotate
            </Button>
            <Button size={26} variant="danger" onClick={() => setRemoving(row.name)}>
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
      <DataReadGate
        read={read}
        target={facts.target}
        lastContact={chrome.lastReadAt}
        now={facts.now}
        actions={chrome.actions}
        loadingTitle="Loading source credentials"
      >
        {(report) => {
          const q = search.trim().toLowerCase();
          const filtered =
            q.length === 0
              ? report
              : report.filter((row) =>
                  [row.name, row.status, ...row.repoPrefixes, ...row.registryHosts]
                    .join(' ')
                    .toLowerCase()
                    .includes(q),
                );
          const sorted = sortRows(filtered, columns, sort);
          return (
            <div className="data-page">
              {receiptText !== null && (
                <div className="data-note-box" role="status">
                  <div>{receiptText}</div>
                  <div style={{ marginTop: 6 }}>
                    <Button size={26} variant="ghost" onClick={() => setReceiptText(null)}>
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
                    placeholder="Filter by credential name, repo prefix, registry host…"
                    value={search}
                    onChange={(event) => setSearch(event.target.value)}
                    aria-label="Filter source credentials"
                  />
                </div>
              </div>

              <DataTable
                label={`Source credentials on ${facts.target}`}
                columns={columns}
                rows={sorted}
                rowKey={(row) => row.name}
                sort={sort}
                onSort={setSort}
                onRowClick={(row) => setSelectedName(row.name)}
                empty={
                  <StatePanel
                    tone="neutral"
                    title={
                      report.length === 0 ? 'No source credentials' : 'No matching credentials'
                    }
                    text={
                      report.length === 0
                        ? 'Register Git and container-registry credentials for private repositories.'
                        : 'Try clearing the search filter or adding a new credential.'
                    }
                  />
                }
              />

              {selectedName !== null && (
                <CredDetailPanel
                  facts={facts}
                  name={selectedName}
                  onRotate={(name) => setRotating(name)}
                  onRemove={(name) => setRemoving(name)}
                  onClose={() => setSelectedName(null)}
                />
              )}
            </div>
          );
        }}
      </DataReadGate>

      {adding && (
        <AddCredModal
          target={facts.target}
          onAdded={(executed) => {
            setAdding(false);
            if (executed.outcome === 'added') {
              setReceiptText(describeAddOutcome(executed).text);
            }
          }}
          onClose={() => setAdding(false)}
        />
      )}

      {rotating !== null && (
        <RotateCredModal
          target={facts.target}
          credName={rotating}
          onRotated={(executed) => {
            setRotating(null);
            setReceiptText(describeRotateOutcome(executed).text);
          }}
          onClose={() => setRotating(null)}
        />
      )}

      {removing !== null && (
        <RemoveCredModal
          target={facts.target}
          credName={removing}
          onRemoved={(executed) => {
            const removedName = removing;
            setRemoving(null);
            if (selectedName === removedName) setSelectedName(null);
            setReceiptText(describeRemoveOutcome(executed).text);
          }}
          onClose={() => setRemoving(null)}
        />
      )}
    </DataPageFrame>
  );
}
