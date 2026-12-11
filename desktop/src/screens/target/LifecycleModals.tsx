// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Modals and state hook for D.12 cluster lifecycle & access operations on TargetScreen:
// - up / apply / cluster-bootstrap / import / destroy (PlanConfirm)
// - kubeconfig + LostAgeKey confirmation + argocd-password + clear_secret_clipboard
// - open argocd port-forward modal + live Ready/Cancel tracking
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { type ReactNode, useCallback, useEffect, useId, useRef, useState } from 'react';
import { AlertCallout } from '../../components/AlertCallout';
import { Button } from '../../components/Button';
import { ErrorPanel } from '../../components/ErrorPanel';
import { TrashIcon } from '../../components/icons';
import { Modal } from '../../components/Modal';
import { PlanConfirm } from '../../components/PlanConfirm';
import { TextField } from '../../components/TextField';
import { useToast } from '../../components/Toast';
import * as api from '../../ipc/api';
import type { ApplyExecuted } from '../../ipc/generated/ApplyExecuted';
import type { ArgocdOpenOutcome } from '../../ipc/generated/ArgocdOpenOutcome';
import type { ClusterAccessStatus } from '../../ipc/generated/ClusterAccessStatus';
import type { ClusterBootstrapExecuted } from '../../ipc/generated/ClusterBootstrapExecuted';
import type { DestroyExecuted } from '../../ipc/generated/DestroyExecuted';
import type { ImportExecuted } from '../../ipc/generated/ImportExecuted';
import type { LifecycleApplyPrepared } from '../../ipc/generated/LifecycleApplyPrepared';
import type { LifecycleArgocdCredsOutcome } from '../../ipc/generated/LifecycleArgocdCredsOutcome';
import type { LifecycleBootstrapPrepared } from '../../ipc/generated/LifecycleBootstrapPrepared';
import type { LifecycleDestroyPrepared } from '../../ipc/generated/LifecycleDestroyPrepared';
import type { LifecycleImportPrepared } from '../../ipc/generated/LifecycleImportPrepared';
import type { LifecycleKubeconfigOutcome } from '../../ipc/generated/LifecycleKubeconfigOutcome';
import type { LifecycleUpPrepared } from '../../ipc/generated/LifecycleUpPrepared';
import type { MachineCatalogue } from '../../ipc/generated/MachineCatalogue';
import type { NoApply } from '../../ipc/generated/NoApply';
import type { NoDestroy } from '../../ipc/generated/NoDestroy';
import type { NoImport } from '../../ipc/generated/NoImport';
import type { NoUp } from '../../ipc/generated/NoUp';
import type { OpId } from '../../ipc/generated/OpId';
import type { PlanView } from '../../ipc/generated/PlanView';
import type { RegionLatency } from '../../ipc/generated/RegionLatency';
import type { UpExecuted } from '../../ipc/generated/UpExecuted';
import { holdPlan } from '../../ipc/heldPlans';
import { attach, cancel as cancelOp, useOperation } from '../../ipc/operations';
import { type OnFailed, OperationFailed, reportUnlessLocked } from '../../ipc/plans';
import { usePlatform } from '../../state/platform';
import { useRead } from '../../state/read';
import { useScope } from '../../state/scope';
import { refreshTargets } from '../../state/targets';
import { defaultRegion, latencyView } from '../machine/catalogue';
import { MachinePicker } from '../machine/MachinePicker';
import type { ArgocdTunnelState } from './ClusterAccessCard';

export type LifecycleModalKind =
  | null
  | { readonly kind: 'up' }
  | { readonly kind: 'apply' }
  | { readonly kind: 'bootstrap' }
  | { readonly kind: 'import' }
  | { readonly kind: 'destroy' }
  | { readonly kind: 'open-argocd' }
  | {
      readonly kind: 'lost-age-key';
      readonly keyPath: string;
      readonly affectedTargets: readonly string[];
    };

function useDiscardReady() {
  return useCallback(<T extends { readonly prepare: string; readonly plan?: PlanView }>(p: T) => {
    if (p.prepare !== 'ready' || p.plan === undefined) return;
    api.opDiscard(p.plan.opId).catch(reportUnlessLocked(`op_discard ${p.plan.opId}`));
  }, []);
}

function noUpMessage(why: NoUp): string {
  switch (why.why) {
    case 'unsupported_provider':
      return `Provider \`${why.provider}\` is not supported for cluster provisioning.`;
    case 'missing_credentials':
      return `Target \`${why.target}\` has no stored Hetzner Cloud token.`;
    case 'missing_server_type':
      return `Target \`${why.target}\` has no Hetzner server type configured. Enter one below.`;
    case 'invalid_ssh_key':
      return why.message;
    case 'lost_age_key':
      return `Age key missing at ${why.keyPath} (affected cached targets: ${why.affectedTargets.join(', ') || 'none'}).`;
  }
}

function noApplyMessage(why: NoApply): string {
  switch (why.why) {
    case 'unsupported_provider':
      return `Provider \`${why.provider}\` is not supported for infrastructure apply.`;
    case 'missing_credentials':
      return `Target \`${why.target}\` has no stored Hetzner Cloud token.`;
    case 'missing_server_type':
      return `Target \`${why.target}\` has no Hetzner server type configured. Enter one below.`;
    case 'invalid_ssh_key':
      return why.message;
  }
}

function noDestroyMessage(why: NoDestroy): string {
  switch (why.why) {
    case 'unsupported_provider':
      return `Provider \`${why.provider}\` does not support infrastructure destroy.`;
    case 'missing_credentials':
      return `Target \`${why.target}\` has no stored Hetzner Cloud token.`;
  }
}

function noImportMessage(why: NoImport): string {
  switch (why.why) {
    case 'already_imported':
      return `Local state already points to server ${why.serverName} (id ${why.serverId}). Enable Force overwrite to replace it.`;
    case 'unsupported_provider':
      return `Provider \`${why.provider}\` is not supported for state import.`;
    case 'missing_credentials':
      return `Target \`${why.target}\` has no stored Hetzner Cloud token.`;
  }
}

export function targetAccessKey(name: string) {
  return ['target-access', name] as const;
}

export function useTargetLifecycle(
  target: string,
  defaultServerType: string | null,
  onFailed: OnFailed,
) {
  const client = useQueryClient();
  const toast = useToast();
  const scope = useScope();
  const accessQuery = useQuery<ClusterAccessStatus>({
    queryKey: targetAccessKey(target),
    queryFn: () => api.targetAccessStatus({ target }),
    retry: false,
  });

  const [modal, setModal] = useState<LifecycleModalKind>(null);
  const [kubeconfigCopyNotice, setKubeconfigCopyNotice] = useState<string | null>(null);
  const [argocdCopyNotice, setArgocdCopyNotice] = useState<string | null>(null);
  const [hasCopiedSecret, setHasCopiedSecret] = useState(false);

  const kubeconfigRead = useRead<LifecycleKubeconfigOutcome>();
  const argocdCredsRead = useRead<LifecycleArgocdCredsOutcome>();

  const [tunnelOpId, setTunnelOpId] = useState<OpId | null>(null);
  const [tunnelAllProjects, setTunnelAllProjects] = useState(false);
  const [tunnelProject, setTunnelProject] = useState<string | null>(null);
  const tunnelView = useOperation(tunnelOpId ?? -1);

  useEffect(() => {
    if (tunnelOpId === null) return;
    return attach(tunnelOpId);
  }, [tunnelOpId]);

  useEffect(() => {
    if (tunnelOpId === null || tunnelView?.end == null) return;
    const end = tunnelView.end;
    setTunnelOpId(null);
    if (end.state === 'failed') {
      onFailed(end.error, 'Open Argo CD');
      return;
    }
    if (end.state === 'cancelled' || end.outcome.status !== 'completed') {
      toast({ message: 'Argo CD port-forward tunnel stopped.', end: 'done' });
      return;
    }
    const outcome = end.outcome.result as ArgocdOpenOutcome | undefined;
    if (outcome?.outcome === 'stopped' || outcome?.outcome === 'exited') {
      toast({ message: 'Argo CD port-forward exited.', end: 'done' });
    } else if (outcome?.outcome === 'invalid_port') {
      onFailed(
        {
          code: null,
          message: 'Local port must be between 1 and 65535.',
          help: null,
          causes: [],
          fields: {},
        },
        'Open Argo CD',
      );
    } else if (outcome?.outcome === 'no_free_local_port') {
      onFailed(
        {
          code: null,
          message: `No free local port found starting at ${outcome.start} (tried ${outcome.tried} ports).`,
          help: null,
          causes: [],
          fields: {},
        },
        'Open Argo CD',
      );
    } else if (outcome?.outcome === 'not_ready') {
      onFailed(
        {
          code: null,
          message: `Argo CD port-forward did not become ready within ${outcome.waitedSecs}s.`,
          help: null,
          causes: [],
          fields: {},
        },
        'Open Argo CD',
      );
    }
  }, [onFailed, toast, tunnelOpId, tunnelView?.end]);

  const invalidateAll = useCallback(() => {
    refreshTargets(client);
    void client.invalidateQueries({ queryKey: targetAccessKey(target) });
  }, [client, target]);

  const copyKubeconfig = useCallback(
    async (refresh: boolean, replaceLostKey = false) => {
      try {
        const outcome = await kubeconfigRead.run(() =>
          api.opStartLifecycleKubeconfig({ target, refresh, replaceLostKey }),
        );
        if (outcome === null || scope.gone()) return;
        if (outcome.outcome === 'lost_age_key') {
          setModal({
            kind: 'lost-age-key',
            keyPath: outcome.keyPath,
            affectedTargets: outcome.affectedTargets,
          });
          return;
        }
        const sourceText = outcome.source === 'cached' ? 'from encrypted cache' : 'via SSH';
        const msg = `Kubeconfig copied (${outcome.serverHost}, ${sourceText}). Clears in ${outcome.clearAfterSecs}s.`;
        setKubeconfigCopyNotice(msg);
        setHasCopiedSecret(true);
        toast({ message: msg, end: 'done' });
        invalidateAll();
      } catch (reason) {
        if (!scope.gone()) {
          onFailed(
            reason instanceof OperationFailed ? reason.error : api.uiErrorOf(reason),
            'Copy kubeconfig',
          );
        }
      }
    },
    [invalidateAll, kubeconfigRead, onFailed, scope, target, toast],
  );

  const copyArgocdPassword = useCallback(
    async (refresh: boolean) => {
      try {
        const outcome = await argocdCredsRead.run(() =>
          api.opStartLifecycleArgocdCreds({ target, refresh }),
        );
        if (outcome === null || scope.gone()) return;
        const sourceText = outcome.source === 'cached' ? 'from cache' : 'from cluster';
        const msg = `Argo CD password for \`${outcome.username}\` copied (${sourceText}). Clears in ${outcome.clearAfterSecs}s.`;
        setArgocdCopyNotice(msg);
        setHasCopiedSecret(true);
        toast({ message: msg, end: 'done' });
        invalidateAll();
      } catch (reason) {
        if (!scope.gone()) {
          onFailed(
            reason instanceof OperationFailed ? reason.error : api.uiErrorOf(reason),
            'Copy Argo CD password',
          );
        }
      }
    },
    [argocdCredsRead, invalidateAll, onFailed, scope, target, toast],
  );

  const clearClipboard = useCallback(async () => {
    try {
      await api.clearSecretClipboard();
      setHasCopiedSecret(false);
      toast({ message: 'Secret clipboard cleared.', end: 'done' });
    } catch (reason) {
      onFailed(api.uiErrorOf(reason), 'Clear secret clipboard');
    }
  }, [onFailed, toast]);

  const stopArgocd = useCallback(async () => {
    if (tunnelOpId === null) return;
    try {
      await cancelOp(tunnelOpId);
    } catch (reason) {
      onFailed(api.uiErrorOf(reason), 'Stop Argo CD tunnel');
    }
  }, [onFailed, tunnelOpId]);

  const tunnel: ArgocdTunnelState | null =
    tunnelOpId !== null
      ? {
          allProjects: tunnelAllProjects,
          project: tunnelProject,
          ready: tunnelView?.ready ?? null,
        }
      : null;

  return {
    access: accessQuery.data ?? null,
    accessError: accessQuery.isError ? api.uiErrorOf(accessQuery.error) : null,
    defaultServerType: accessQuery.data?.serverType ?? defaultServerType,
    modal,
    setModal,
    kubeconfigCopying: kubeconfigRead.state.status === 'running',
    argocdCopying: argocdCredsRead.state.status === 'running',
    kubeconfigCopyNotice,
    argocdCopyNotice,
    hasCopiedSecret,
    tunnel,
    copyKubeconfig,
    copyArgocdPassword,
    clearClipboard,
    startArgocdTunnel: (
      opId: OpId,
      allProjects: boolean,
      copiedPassword: boolean,
      project?: string | null,
    ) => {
      setTunnelAllProjects(allProjects);
      setTunnelProject(project ?? null);
      setTunnelOpId(opId);
      if (copiedPassword) setHasCopiedSecret(true);
    },
    stopArgocd,
    onMutated: (msg: string) => {
      toast({ message: msg, end: 'done' });
      invalidateAll();
    },
    onFailed,
  };
}

export function LifecycleModalHost({
  target,
  defaultServerType,
  modal,
  onClose,
  onMutated,
  onFailed,
  onReplaceLostKey,
  onTunnelStarted,
}: {
  readonly target: string;
  readonly defaultServerType: string | null;
  readonly modal: LifecycleModalKind;
  readonly onClose: () => void;
  readonly onMutated: (message: string) => void;
  readonly onFailed: OnFailed;
  readonly onReplaceLostKey: () => void;
  readonly onTunnelStarted: (
    opId: OpId,
    allProjects: boolean,
    copiedPassword: boolean,
    project?: string | null,
  ) => void;
}): ReactNode {
  if (modal === null) return null;
  switch (modal.kind) {
    case 'up':
      return (
        <LifecycleUpModal
          target={target}
          defaultServerType={defaultServerType}
          onDone={(res) => {
            onMutated(
              `Cluster \`${res.clusterName}\` ready on tier ${res.tier} (PlatformStack ${res.platformVersion}).`,
            );
            onClose();
          }}
          onFailed={onFailed}
          onClose={onClose}
        />
      );
    case 'apply':
      return (
        <LifecycleApplyModal
          target={target}
          defaultServerType={defaultServerType}
          onDone={(res) => {
            onMutated(
              `Applied infrastructure for ${res.clusterName} (${res.actionsApplied} actions).`,
            );
            onClose();
          }}
          onFailed={onFailed}
          onClose={onClose}
        />
      );
    case 'bootstrap':
      return (
        <LifecycleBootstrapModal
          target={target}
          onDone={(res) => {
            onMutated(
              `Bootstrapped PlatformStack ${res.platformVersion} (tier ${res.tier}, ${res.stepsCompleted} stages).`,
            );
            onClose();
          }}
          onFailed={onFailed}
          onClose={onClose}
        />
      );
    case 'import':
      return (
        <LifecycleImportModal
          target={target}
          onDone={(res) => {
            onMutated(
              `Imported ${res.clusterName} (${res.serverName}, id ${res.serverId}) into local state.`,
            );
            onClose();
          }}
          onFailed={onFailed}
          onClose={onClose}
        />
      );
    case 'destroy':
      return (
        <LifecycleDestroyModal
          target={target}
          onDone={(res) => {
            onMutated(
              `Destroyed ${res.destroyedCount} Hetzner resources for ${res.target}${res.localStateCleared ? ' and cleared local state' : ''}.`,
            );
            onClose();
          }}
          onFailed={onFailed}
          onClose={onClose}
        />
      );
    case 'lost-age-key':
      return (
        <Modal
          title="Encrypted cache key is missing"
          width={480}
          onClose={onClose}
          footer={
            <>
              <Button onClick={onClose}>Cancel</Button>
              <Button
                variant="primary"
                onClick={() => {
                  onClose();
                  onReplaceLostKey();
                }}
              >
                Replace age key &amp; re-fetch
              </Button>
            </>
          }
        >
          <div className="form-stack">
            <AlertCallout tone="warn" title="Cannot decrypt previously sealed cache entries">
              The age identity file at <code>{modal.keyPath}</code> is missing. Generating a new key
              will allow fetching fresh secrets, while existing sealed caches cannot be decrypted
              without the old key.
            </AlertCallout>
            <p className="card-note">
              Affected targets: {modal.affectedTargets.join(', ') || target}
            </p>
          </div>
        </Modal>
      );
    case 'open-argocd':
      return (
        <OpenArgocdModal
          target={target}
          onStarted={(opId, allProjects, copiedCreds, project) => {
            onTunnelStarted(opId, allProjects, copiedCreds, project);
            onClose();
          }}
          onFailed={onFailed}
          onClose={onClose}
        />
      );
  }
}

export function TargetCataloguePicker({
  target,
  sku,
  onPickSku,
  onExpandedChange,
}: {
  readonly target: string;
  readonly sku: string;
  readonly onPickSku: (sku: string) => void;
  readonly onExpandedChange?: (expanded: boolean) => void;
}): ReactNode {
  const [expanded, setExpanded] = useState(false);
  const [region, setRegion] = useState<string>('');
  const catalogueRead = useRead<MachineCatalogue>();
  const latencyRead = useRead<RegionLatency[]>();
  const { run: runCatalogue } = catalogueRead;
  const { run: runLatency } = latencyRead;

  const loadCatalogue = useCallback(() => {
    void runCatalogue(() => api.opStartMachineCatalogue({ kind: 'target', name: target })).then(
      (cat) => {
        if (cat === null) return;
        setRegion((prev) => (prev !== '' ? prev : (defaultRegion(cat) ?? '')));
        const regions = [...new Set(cat.offers.map((o) => o.location))].sort();
        if (regions.length > 0) {
          void runLatency(() => api.opStartRegionLatencies(regions));
        }
      },
    );
  }, [runCatalogue, runLatency, target]);

  const { latencies, latencyProblem } = latencyView(latencyRead.state, latencyRead.reset);
  const state = catalogueRead.state;
  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: 8 }}>
      <div>
        <Button
          size={26}
          variant="secondary"
          onClick={() => {
            const next = !expanded;
            setExpanded(next);
            onExpandedChange?.(next);
            if (next && state.status === 'idle') loadCatalogue();
          }}
        >
          {expanded ? 'Hide machine catalogue' : 'Choose from machine catalogue…'}
        </Button>
      </div>
      {expanded && (
        <div>
          {state.status === 'done' ? (
            <MachinePicker
              catalogue={state.data}
              latencies={latencies}
              latencyProblem={latencyProblem}
              region={region}
              sku={sku.trim() === '' ? null : sku.trim()}
              onRegion={setRegion}
              onSku={onPickSku}
            />
          ) : state.status === 'failed' ? (
            <>
              <ErrorPanel error={state.error} />
              <Button size={26} onClick={loadCatalogue}>
                Retry catalogue
              </Button>
            </>
          ) : (
            <p className="card-note">Reading provider machine catalogue…</p>
          )}
        </div>
      )}
    </div>
  );
}

function LifecycleUpModal({
  target,
  defaultServerType,
  onDone,
  onFailed,
  onClose,
}: {
  readonly target: string;
  readonly defaultServerType: string | null;
  readonly onDone: (res: UpExecuted) => void;
  readonly onFailed: OnFailed;
  readonly onClose: () => void;
}) {
  const scope = useScope();
  const { auth } = usePlatform();
  const [serverType, setServerType] = useState(defaultServerType ?? '');
  const [catalogueOpen, setCatalogueOpen] = useState(false);
  const [preparing, setPreparing] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const [plan, setPlan] = useState<PlanView | null>(null);
  const prepareRead = useRead<LifecycleUpPrepared>();
  const discardReady = useDiscardReady();
  const alive = useRef(true);

  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  const handlePrepare = async () => {
    if (preparing) return;
    setRefusal(null);
    setPreparing(true);
    try {
      const prepared = await prepareRead.run(
        () =>
          api.opStartLifecycleUpPrepare({
            target,
            serverType: serverType.trim() === '' ? null : serverType.trim(),
          }),
        discardReady,
      );
      if (prepared === null || !alive.current || scope.gone()) {
        if (prepared !== null) discardReady(prepared);
        return;
      }
      if (prepared.prepare === 'refused') {
        setRefusal(noUpMessage(prepared.why));
        return;
      }
      holdPlan(scope, prepared.plan.opId);
      setPlan(prepared.plan);
    } catch (reason) {
      if (alive.current && !scope.gone()) {
        onFailed(reason instanceof OperationFailed ? reason.error : api.uiErrorOf(reason), 'Up');
        onClose();
      }
    } finally {
      if (alive.current) setPreparing(false);
    }
  };

  if (plan !== null) {
    return (
      <PlanConfirm
        view={plan}
        title={`Provision & bootstrap ${target}`}
        confirmLabel="Run up"
        auth={auth}
        onDone={(res) => onDone(res as unknown as UpExecuted)}
        onFailed={onFailed}
        onClose={onClose}
      />
    );
  }

  return (
    <Modal
      title="Provision &amp; bootstrap cluster"
      sub={`Reconcile infrastructure, fetch kubeconfig, and install PlatformStack on ${target}.`}
      width={catalogueOpen ? 760 : 480}
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose}>Cancel</Button>
          <Button variant="primary" pending={preparing} onClick={() => void handlePrepare()}>
            {preparing ? 'Preparing…' : 'Review plan'}
          </Button>
        </>
      }
    >
      <div className="form-stack">
        {refusal !== null && (
          <ErrorPanel
            error={{ code: null, message: refusal, help: null, causes: [], fields: {} }}
          />
        )}
        <TextField
          label="Hetzner server type (optional override)"
          value={serverType}
          onChange={setServerType}
          placeholder="cx22"
        />
        <TargetCataloguePicker
          target={target}
          sku={serverType}
          onPickSku={setServerType}
          onExpandedChange={setCatalogueOpen}
        />
      </div>
    </Modal>
  );
}

function LifecycleApplyModal({
  target,
  defaultServerType,
  onDone,
  onFailed,
  onClose,
}: {
  readonly target: string;
  readonly defaultServerType: string | null;
  readonly onDone: (res: ApplyExecuted) => void;
  readonly onFailed: OnFailed;
  readonly onClose: () => void;
}) {
  const scope = useScope();
  const { auth } = usePlatform();
  const [serverType, setServerType] = useState(defaultServerType ?? '');
  const [catalogueOpen, setCatalogueOpen] = useState(false);
  const [preparing, setPreparing] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const [plan, setPlan] = useState<PlanView | null>(null);
  const prepareRead = useRead<LifecycleApplyPrepared>();
  const discardReady = useDiscardReady();
  const alive = useRef(true);

  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  const handlePrepare = async () => {
    if (preparing) return;
    setRefusal(null);
    setPreparing(true);
    try {
      const prepared = await prepareRead.run(
        () =>
          api.opStartLifecycleApplyPrepare({
            target,
            serverType: serverType.trim() === '' ? null : serverType.trim(),
          }),
        discardReady,
      );
      if (prepared === null || !alive.current || scope.gone()) {
        if (prepared !== null) discardReady(prepared);
        return;
      }
      if (prepared.prepare === 'refused') {
        setRefusal(noApplyMessage(prepared.why));
        return;
      }
      holdPlan(scope, prepared.plan.opId);
      setPlan(prepared.plan);
    } catch (reason) {
      if (alive.current && !scope.gone()) {
        onFailed(reason instanceof OperationFailed ? reason.error : api.uiErrorOf(reason), 'Apply');
        onClose();
      }
    } finally {
      if (alive.current) setPreparing(false);
    }
  };

  if (plan !== null) {
    return (
      <PlanConfirm
        view={plan}
        title={`Apply infrastructure · ${target}`}
        confirmLabel="Apply"
        auth={auth}
        onDone={(res) => onDone(res as unknown as ApplyExecuted)}
        onFailed={onFailed}
        onClose={onClose}
      />
    );
  }

  return (
    <Modal
      title="Apply Hetzner infrastructure"
      sub={`Reconcile SSH key, network, firewall, and server for ${target}.`}
      width={catalogueOpen ? 760 : 480}
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose}>Cancel</Button>
          <Button variant="primary" pending={preparing} onClick={() => void handlePrepare()}>
            {preparing ? 'Preparing…' : 'Review plan'}
          </Button>
        </>
      }
    >
      <div className="form-stack">
        {refusal !== null && (
          <ErrorPanel
            error={{ code: null, message: refusal, help: null, causes: [], fields: {} }}
          />
        )}
        <TextField
          label="Hetzner server type (optional override)"
          value={serverType}
          onChange={setServerType}
          placeholder="cx22"
        />
        <TargetCataloguePicker
          target={target}
          sku={serverType}
          onPickSku={setServerType}
          onExpandedChange={setCatalogueOpen}
        />
      </div>
    </Modal>
  );
}

function LifecycleBootstrapModal({
  target,
  onDone,
  onFailed,
  onClose,
}: {
  readonly target: string;
  readonly onDone: (res: ClusterBootstrapExecuted) => void;
  readonly onFailed: OnFailed;
  readonly onClose: () => void;
}) {
  const scope = useScope();
  const { auth } = usePlatform();
  const [skipCilium, setSkipCilium] = useState(false);
  const [ciliumIpv4Only, setCiliumIpv4Only] = useState(false);
  const [platformVersion, setPlatformVersion] = useState('');
  const [preparing, setPreparing] = useState(false);
  const [plan, setPlan] = useState<PlanView | null>(null);
  const prepareRead = useRead<LifecycleBootstrapPrepared>();
  const discardReady = useDiscardReady();
  const skipId = useId();
  const ipv4Id = useId();
  const alive = useRef(true);

  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  const handlePrepare = async () => {
    if (preparing) return;
    setPreparing(true);
    try {
      const prepared = await prepareRead.run(
        () =>
          api.opStartLifecycleBootstrapPrepare({
            target,
            skipCilium,
            ciliumIpv4Only,
            platformVersion: platformVersion.trim() === '' ? null : platformVersion.trim(),
          }),
        discardReady,
      );
      if (prepared === null || !alive.current || scope.gone()) {
        if (prepared !== null) discardReady(prepared);
        return;
      }
      holdPlan(scope, prepared.plan.opId);
      setPlan(prepared.plan);
    } catch (reason) {
      if (alive.current && !scope.gone()) {
        onFailed(
          reason instanceof OperationFailed ? reason.error : api.uiErrorOf(reason),
          'Bootstrap cluster',
        );
        onClose();
      }
    } finally {
      if (alive.current) setPreparing(false);
    }
  };

  if (plan !== null) {
    return (
      <PlanConfirm
        view={plan}
        title={`Bootstrap cluster · ${target}`}
        confirmLabel="Bootstrap"
        auth={auth}
        onDone={(res) => onDone(res as unknown as ClusterBootstrapExecuted)}
        onFailed={onFailed}
        onClose={onClose}
      />
    );
  }

  return (
    <Modal
      title="Bootstrap GitOps control plane"
      sub={`Run the 6-stage loader (Cilium, Argo CD, CRDs, PlatformStack) on ${target}.`}
      width={480}
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose}>Cancel</Button>
          <Button variant="primary" pending={preparing} onClick={() => void handlePrepare()}>
            {preparing ? 'Preparing…' : 'Review plan'}
          </Button>
        </>
      }
    >
      <div className="form-stack">
        <TextField
          label="Platform version pin (optional)"
          value={platformVersion}
          onChange={setPlatformVersion}
          placeholder="channel latest"
        />
        <label htmlFor={skipId} style={{ display: 'flex', gap: 8, alignItems: 'center' }}>
          <input
            id={skipId}
            type="checkbox"
            checked={skipCilium}
            onChange={(e) => setSkipCilium(e.target.checked)}
          />
          <span>Skip Cilium CNI stage</span>
        </label>
        <label htmlFor={ipv4Id} style={{ display: 'flex', gap: 8, alignItems: 'center' }}>
          <input
            id={ipv4Id}
            type="checkbox"
            checked={ciliumIpv4Only}
            onChange={(e) => setCiliumIpv4Only(e.target.checked)}
          />
          <span>Cilium IPv4-only mode</span>
        </label>
      </div>
    </Modal>
  );
}

function LifecycleImportModal({
  target,
  onDone,
  onFailed,
  onClose,
}: {
  readonly target: string;
  readonly onDone: (res: ImportExecuted) => void;
  readonly onFailed: OnFailed;
  readonly onClose: () => void;
}) {
  const scope = useScope();
  const { auth } = usePlatform();
  const [force, setForce] = useState(false);
  const [preparing, setPreparing] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const [plan, setPlan] = useState<PlanView | null>(null);
  const prepareRead = useRead<LifecycleImportPrepared>();
  const discardReady = useDiscardReady();
  const forceId = useId();
  const alive = useRef(true);

  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  const handlePrepare = async () => {
    if (preparing) return;
    setRefusal(null);
    setPreparing(true);
    try {
      const prepared = await prepareRead.run(
        () => api.opStartLifecycleImportPrepare({ target, force }),
        discardReady,
      );
      if (prepared === null || !alive.current || scope.gone()) {
        if (prepared !== null) discardReady(prepared);
        return;
      }
      if (prepared.prepare === 'refused') {
        setRefusal(noImportMessage(prepared.why));
        return;
      }
      if (prepared.prepare === 'nothing_found') {
        setRefusal(`No apprafter=true server found for cluster ${prepared.clusterName}.`);
        return;
      }
      holdPlan(scope, prepared.plan.opId);
      setPlan(prepared.plan);
    } catch (reason) {
      if (alive.current && !scope.gone()) {
        onFailed(
          reason instanceof OperationFailed ? reason.error : api.uiErrorOf(reason),
          'Import state',
        );
        onClose();
      }
    } finally {
      if (alive.current) setPreparing(false);
    }
  };

  if (plan !== null) {
    return (
      <PlanConfirm
        view={plan}
        title={`Import state · ${target}`}
        confirmLabel="Import state"
        auth={auth}
        onDone={(res) => onDone(res as unknown as ImportExecuted)}
        onFailed={onFailed}
        onClose={onClose}
      />
    );
  }

  return (
    <Modal
      title="Import cluster state from Hetzner Cloud"
      sub={`Query apprafter=true resources and rebuild state.json for ${target}.`}
      width={480}
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose}>Cancel</Button>
          <Button variant="primary" pending={preparing} onClick={() => void handlePrepare()}>
            {preparing ? 'Scanning…' : 'Scan resources'}
          </Button>
        </>
      }
    >
      <div className="form-stack">
        {refusal !== null && (
          <ErrorPanel
            error={{ code: null, message: refusal, help: null, causes: [], fields: {} }}
          />
        )}
        <label htmlFor={forceId} style={{ display: 'flex', gap: 8, alignItems: 'center' }}>
          <input
            id={forceId}
            type="checkbox"
            checked={force}
            onChange={(e) => setForce(e.target.checked)}
          />
          <span>Force overwrite existing or unreadable state.json</span>
        </label>
      </div>
    </Modal>
  );
}

function LifecycleDestroyModal({
  target,
  onDone,
  onFailed,
  onClose,
}: {
  readonly target: string;
  readonly onDone: (res: DestroyExecuted) => void;
  readonly onFailed: OnFailed;
  readonly onClose: () => void;
}) {
  const scope = useScope();
  const { auth } = usePlatform();
  const [prepared, setPrepared] = useState<LifecycleDestroyPrepared | null>(null);
  const prepareRead = useRead<LifecycleDestroyPrepared>();
  const discardReady = useDiscardReady();
  const runPrepareRef = useRef(prepareRead.run);
  runPrepareRef.current = prepareRead.run;
  const onFailedRef = useRef(onFailed);
  onFailedRef.current = onFailed;
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;

  useEffect(() => {
    let mounted = true;
    void (async () => {
      try {
        const res = await runPrepareRef.current(
          () => api.opStartLifecycleDestroyPrepare({ target }),
          discardReady,
        );
        if (!mounted || res === null || scope.gone()) {
          if (res !== null) discardReady(res);
          return;
        }
        if (res.prepare === 'ready') holdPlan(scope, res.plan.opId);
        setPrepared(res);
      } catch (reason) {
        if (mounted && !scope.gone()) {
          onFailedRef.current(
            reason instanceof OperationFailed ? reason.error : api.uiErrorOf(reason),
            'Destroy infrastructure',
          );
          onCloseRef.current();
        }
      }
    })();
    return () => {
      mounted = false;
    };
  }, [discardReady, scope, target]);

  if (prepared === null) {
    return (
      <Modal
        title="Inspecting live Hetzner resources…"
        width={480}
        onClose={onClose}
        footer={<Button onClick={onClose}>Cancel</Button>}
      >
        <p className="card-note">
          Scanning all <code>apprafter=true</code> servers, networks, firewalls, and floating IPs in
          this Hetzner project…
        </p>
      </Modal>
    );
  }

  if (prepared.prepare === 'nothing_to_destroy') {
    return (
      <Modal
        title="Nothing to destroy"
        width={460}
        onClose={onClose}
        footer={
          <Button variant="primary" onClick={onClose}>
            Close
          </Button>
        }
      >
        <p className="card-note">
          No <code>apprafter=true</code> Hetzner Cloud resources or provisioned local state were
          found for <strong>{prepared.target}</strong>.
        </p>
      </Modal>
    );
  }

  if (prepared.prepare === 'refused') {
    return (
      <Modal
        title="Cannot destroy infrastructure"
        width={460}
        onClose={onClose}
        footer={
          <Button variant="primary" onClick={onClose}>
            Close
          </Button>
        }
      >
        <ErrorPanel
          error={{
            code: null,
            message: noDestroyMessage(prepared.why),
            help: null,
            causes: [],
            fields: {},
          }}
        />
      </Modal>
    );
  }

  return (
    <PlanConfirm
      view={prepared.plan}
      title={`Destroy infrastructure for ${target}?`}
      icon={TrashIcon}
      confirmLabel="Destroy all resources"
      requireText={target}
      width={520}
      body={
        <AlertCallout tone="err" title="Project-wide destructive teardown">
          This permanently deletes all {prepared.resourceCount} live <code>apprafter=true</code>{' '}
          resources in the Hetzner Cloud project for <strong>{prepared.clusterName}</strong>
          {prepared.clearsLocalState ? ' and clears local provisioned state.' : '.'}
        </AlertCallout>
      }
      auth={auth}
      onDone={(res) => onDone(res as unknown as DestroyExecuted)}
      onFailed={onFailed}
      onClose={onClose}
    />
  );
}

const ARGOCD_PROJECT_PRESETS = ['apps,default', 'apps', 'platform', 'platform-providers'] as const;

function OpenArgocdModal({
  target,
  onStarted,
  onFailed,
  onClose,
}: {
  readonly target: string;
  readonly onStarted: (
    opId: OpId,
    allProjects: boolean,
    copiedCreds: boolean,
    project: string | null,
  ) => void;
  readonly onFailed: OnFailed;
  readonly onClose: () => void;
}) {
  const [allProjects, setAllProjects] = useState(false);
  const [project, setProject] = useState('');
  const [localPort, setLocalPort] = useState('');
  const [openBrowser, setOpenBrowser] = useState(false);
  const [copyCredentials, setCopyCredentials] = useState(true);
  const [starting, setStarting] = useState(false);
  const [validationError, setValidationError] = useState<string | null>(null);
  const allProjectsId = useId();
  const openBrowserId = useId();
  const copyCredsId = useId();

  const handleStart = async () => {
    if (starting) return;
    setValidationError(null);
    let parsedPort: number | null = null;
    if (localPort.trim() !== '') {
      const n = Number(localPort.trim());
      if (!Number.isInteger(n) || n < 1 || n > 65535) {
        setValidationError('Local port must be an integer between 1 and 65535.');
        return;
      }
      parsedPort = n;
    }
    const projectTrimmed = project.trim();
    const resolvedProject = allProjects || projectTrimmed === '' ? null : projectTrimmed;
    setStarting(true);
    try {
      const opId = await api.opStartLifecycleOpenArgocd({
        target,
        allProjects,
        project: resolvedProject,
        localPort: parsedPort,
        openBrowser,
        copyCredentials,
      });
      onStarted(opId, allProjects, copyCredentials, resolvedProject);
    } catch (reason) {
      onFailed(api.uiErrorOf(reason), 'Open Argo CD');
      onClose();
    } finally {
      setStarting(false);
    }
  };

  return (
    <Modal
      title="Open Argo CD tunnel"
      sub={`Start a managed loopback port-forward to argocd/argocd-server on ${target}.`}
      width={460}
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose}>Cancel</Button>
          <Button variant="primary" pending={starting} onClick={() => void handleStart()}>
            {starting ? 'Starting…' : 'Start tunnel'}
          </Button>
        </>
      }
    >
      <div className="form-stack">
        {validationError !== null && (
          <ErrorPanel
            error={{ code: null, message: validationError, help: null, causes: [], fields: {} }}
          />
        )}
        <TextField
          label="Local port (optional, defaults to 8080 window)"
          value={localPort}
          onChange={setLocalPort}
          placeholder="8080"
        />
        <TextField
          label="Project filter (--project, optional)"
          value={allProjects ? '' : project}
          onChange={setProject}
          placeholder="apps,default"
          disabled={allProjects}
          hint="Defaults to apps,default; comma-separated AppProjects."
        />
        {!allProjects && (
          <div style={{ display: 'flex', flexWrap: 'wrap', gap: 6 }}>
            {ARGOCD_PROJECT_PRESETS.map((preset) => (
              <Button
                key={preset}
                size={26}
                variant={project.trim() === preset ? 'primary' : 'secondary'}
                onClick={() => setProject(preset)}
              >
                {preset}
              </Button>
            ))}
          </div>
        )}
        <label htmlFor={allProjectsId} style={{ display: 'flex', gap: 8, alignItems: 'center' }}>
          <input
            id={allProjectsId}
            type="checkbox"
            checked={allProjects}
            onChange={(e) => setAllProjects(e.target.checked)}
          />
          <span>Show all Argo CD projects (omit apps,default filter)</span>
        </label>
        <label htmlFor={copyCredsId} style={{ display: 'flex', gap: 8, alignItems: 'center' }}>
          <input
            id={copyCredsId}
            type="checkbox"
            checked={copyCredentials}
            onChange={(e) => setCopyCredentials(e.target.checked)}
          />
          <span>Copy Argo CD admin password to concealed clipboard</span>
        </label>
        <label htmlFor={openBrowserId} style={{ display: 'flex', gap: 8, alignItems: 'center' }}>
          <input
            id={openBrowserId}
            type="checkbox"
            checked={openBrowser}
            onChange={(e) => setOpenBrowser(e.target.checked)}
          />
          <span>Open Argo CD URL in browser automatically when ready</span>
        </label>
      </div>
    </Modal>
  );
}
