// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Modals and reviewed-plan confirmations for D.10 Platform control-plane actions:
// upgrade (with upstream recheck / cached), component freeze & unfreeze,
// autoscale mode, default environment, and destructive platform rescue.
import { type ReactNode, useCallback, useEffect, useId, useRef, useState } from 'react';
import { AlertCallout } from '../../components/AlertCallout';
import { Button } from '../../components/Button';
import { ErrorPanel } from '../../components/ErrorPanel';
import { Modal } from '../../components/Modal';
import { PlanConfirm } from '../../components/PlanConfirm';
import { TextField } from '../../components/TextField';
import {
  opDiscard,
  opStartPlatformAutoscaleSetPrepare,
  opStartPlatformEnvSetPrepare,
  opStartPlatformFreezePrepare,
  opStartPlatformRescuePrepare,
  opStartPlatformUnfreezePrepare,
  opStartPlatformUpgradePrepare,
} from '../../ipc/api';
import type { AutoscaleMode } from '../../ipc/generated/AutoscaleMode';
import type { Component as PlatformComponentRow } from '../../ipc/generated/Component';
import type { OpId } from '../../ipc/generated/OpId';
import type { PlanView } from '../../ipc/generated/PlanView';
import type { PlatformAutoscaleExecuted } from '../../ipc/generated/PlatformAutoscaleExecuted';
import type { PlatformAutoscaleSetForm } from '../../ipc/generated/PlatformAutoscaleSetForm';
import type { PlatformAutoscaleSetPrepared } from '../../ipc/generated/PlatformAutoscaleSetPrepared';
import type { PlatformEnvExecuted } from '../../ipc/generated/PlatformEnvExecuted';
import type { PlatformEnvSetForm } from '../../ipc/generated/PlatformEnvSetForm';
import type { PlatformEnvSetPrepared } from '../../ipc/generated/PlatformEnvSetPrepared';
import type { PlatformFreezeExecuted } from '../../ipc/generated/PlatformFreezeExecuted';
import type { PlatformFreezeForm } from '../../ipc/generated/PlatformFreezeForm';
import type { PlatformFreezePrepared } from '../../ipc/generated/PlatformFreezePrepared';
import type { PlatformRescueForm } from '../../ipc/generated/PlatformRescueForm';
import type { PlatformRescuePrepared } from '../../ipc/generated/PlatformRescuePrepared';
import type { PlatformUnfreezeExecuted } from '../../ipc/generated/PlatformUnfreezeExecuted';
import type { PlatformUnfreezeForm } from '../../ipc/generated/PlatformUnfreezeForm';
import type { PlatformUnfreezePrepared } from '../../ipc/generated/PlatformUnfreezePrepared';
import type { PlatformUpgradeExecuted } from '../../ipc/generated/PlatformUpgradeExecuted';
import type { PlatformUpgradeForm } from '../../ipc/generated/PlatformUpgradeForm';
import type { PlatformUpgradePrepared } from '../../ipc/generated/PlatformUpgradePrepared';
import type { RescueExecuted } from '../../ipc/generated/RescueExecuted';
import { holdPlan } from '../../ipc/heldPlans';
import { reportUnlessLocked } from '../../ipc/plans';
import { usePlatform } from '../../state/platform';
import { useRead } from '../../state/read';
import { useScope } from '../../state/scope';
import { useShownFailure } from '../../state/shownFailure';
import {
  AUTOSCALE_MODES,
  describeAutoscaleOutcome,
  describeEnvOutcome,
  describeFreezeOutcome,
  describeRescueOutcome,
  describeUnfreezeOutcome,
  describeUpgradeOutcome,
  type OutcomeMessage,
} from './platformCopy';

interface PreparedEnvelope {
  readonly prepare: string;
}

function useDiscardReady() {
  return useCallback(<T extends PreparedEnvelope & { plan?: PlanView }>(prepared: T): void => {
    if (prepared.prepare !== 'ready' || prepared.plan === undefined) return;
    opDiscard(prepared.plan.opId).catch(reportUnlessLocked(`op_discard ${prepared.plan.opId}`));
  }, []);
}

export function PlatformUpgradeModal({
  target,
  currentPin,
  initialStrategy,
  initialVersion,
  knownVersions,
  prepare = opStartPlatformUpgradePrepare,
  onDone,
  onClose,
}: {
  readonly target: string;
  readonly currentPin: string | null;
  readonly initialStrategy?: 'channel' | 'pin' | undefined;
  readonly initialVersion?: string | undefined;
  readonly knownVersions?:
    | readonly { readonly version: string; readonly tag: string }[]
    | undefined;
  readonly prepare?: ((args: PlatformUpgradeForm) => Promise<OpId>) | undefined;
  readonly onDone: (message: OutcomeMessage) => void;
  readonly onClose: () => void;
}): ReactNode {
  const scope = useScope();
  const { auth } = usePlatform();
  const [strategy, setStrategy] = useState<'channel' | 'pin'>(
    initialStrategy ?? (currentPin !== null ? 'pin' : 'channel'),
  );
  const [toVersion, setToVersion] = useState(initialVersion ?? currentPin ?? '');
  const [cached, setCached] = useState(false);
  const [preparing, setPreparing] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const [plan, setPlan] = useState<PlanView | null>(null);
  const [failure, showFailure] = useShownFailure();
  const prepareRead = useRead<PlatformUpgradePrepared>();
  const discardIfReady = useDiscardReady();
  const alive = useRef(true);
  const cachedId = useId();

  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  useEffect(() => {
    if (!alive.current || scope.gone()) return;
    if (prepareRead.state.status === 'failed') showFailure(prepareRead.state.error);
    else if (prepareRead.state.status === 'cancelled') {
      setRefusal('Preparation was cancelled before it completed.');
    }
  }, [prepareRead.state, scope, showFailure]);

  const handlePrepare = async () => {
    if (preparing) return;
    setRefusal(null);
    showFailure(null);
    const trimmed = toVersion.trim();
    if (strategy === 'pin' && trimmed === '') {
      setRefusal('Enter a version to pin to, or select channel latest.');
      return;
    }
    setPreparing(true);
    const form: PlatformUpgradeForm = {
      target,
      to: strategy === 'pin' ? trimmed : null,
      cached,
    };
    const prepared = await prepareRead.run(() => prepare(form), discardIfReady);
    setPreparing(false);
    if (prepared === null) return;
    if (!alive.current || scope.gone()) {
      discardIfReady(prepared);
      return;
    }
    if (prepared.prepare === 'platform_stack_missing') {
      setRefusal('PlatformStack apprafter-system/default was not found on this cluster.');
      return;
    }
    if (prepared.prepare === 'invalid_input') {
      setRefusal(prepared.detail);
      return;
    }
    holdPlan(scope, prepared.plan.opId);
    setPlan(prepared.plan);
  };

  if (plan !== null) {
    return (
      <PlanConfirm
        view={plan}
        title={
          strategy === 'pin' ? `Pin platform to ${toVersion.trim()}` : 'Upgrade platform stack'
        }
        confirmLabel={strategy === 'pin' ? 'Pin version' : 'Upgrade to channel latest'}
        auth={auth}
        onDone={(res) => {
          setPlan(null);
          onDone(describeUpgradeOutcome(res as unknown as PlatformUpgradeExecuted));
          onClose();
        }}
        onFailed={(error, change) => {
          setPlan(null);
          showFailure(error, change);
        }}
        onClose={() => setPlan(null)}
      />
    );
  }

  if (failure !== null) {
    return (
      <Modal
        title={failure.change ?? 'Upgrade platform'}
        width={520}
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
      title="Upgrade platform"
      width={520}
      layer="form"
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose} disabled={preparing}>
            Cancel
          </Button>
          <Button variant="primary" onClick={() => void handlePrepare()} pending={preparing}>
            {preparing ? 'Preparing…' : 'Review plan'}
          </Button>
        </>
      }
    >
      <div className="platform-modal-stack">
        {refusal !== null && (
          <AlertCallout tone="warn" title="Cannot prepare upgrade" role="alert">
            {refusal}
          </AlertCallout>
        )}
        <div className="platform-radio-group" role="radiogroup" aria-label="Upgrade mode">
          <label className="platform-choice">
            <input
              type="radio"
              name="upgrade-strategy"
              checked={strategy === 'channel'}
              onChange={() => setStrategy('channel')}
            />
            <span>Track channel latest (clears pin, enables auto-upgrade)</span>
          </label>
          <label className="platform-choice">
            <input
              type="radio"
              name="upgrade-strategy"
              checked={strategy === 'pin'}
              onChange={() => setStrategy('pin')}
            />
            <span>Pin to an explicit platform version</span>
          </label>
        </div>
        {strategy === 'pin' && (
          <>
            {knownVersions !== undefined && knownVersions.length > 0 && (
              <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
                <span style={{ fontSize: 12, color: 'var(--fg-muted)' }}>
                  Reported &amp; history releases
                </span>
                <div style={{ display: 'flex', flexWrap: 'wrap', gap: 6 }}>
                  {knownVersions.map((entry) => (
                    <Button
                      key={entry.version}
                      size={26}
                      variant={toVersion.trim() === entry.version ? 'primary' : 'secondary'}
                      onClick={() => setToVersion(entry.version)}
                    >
                      {`${entry.version} (${entry.tag})`}
                    </Button>
                  ))}
                </div>
              </div>
            )}
            <TextField
              label="Target version (--to)"
              placeholder="0.2.80"
              value={toVersion}
              onChange={setToVersion}
              hint="Writes spec.pin on PlatformStack/default."
            />
          </>
        )}
        <label className="platform-choice" htmlFor={cachedId}>
          <input
            id={cachedId}
            type="checkbox"
            checked={cached}
            onChange={(e) => setCached(e.target.checked)}
          />
          <span>Skip upstream recheck and use cached index (--cached)</span>
        </label>
      </div>
    </Modal>
  );
}

export function PlatformFreezeModal({
  target,
  initialComponent = '',
  initialVersion = null,
  components = [],
  prepare = opStartPlatformFreezePrepare,
  onDone,
  onClose,
}: {
  readonly target: string;
  readonly initialComponent?: string | undefined;
  readonly initialVersion?: string | null | undefined;
  readonly components?: readonly PlatformComponentRow[] | undefined;
  readonly prepare?: ((args: PlatformFreezeForm) => Promise<OpId>) | undefined;
  readonly onDone: (message: OutcomeMessage) => void;
  readonly onClose: () => void;
}): ReactNode {
  const scope = useScope();
  const { auth } = usePlatform();
  const componentSelectId = useId();
  const hasKnownMatch =
    initialComponent !== '' && components.some((c) => c.name === initialComponent);
  const initialPick =
    components.length === 0
      ? '__custom__'
      : initialComponent === ''
        ? (components[0]?.name ?? '__custom__')
        : hasKnownMatch
          ? initialComponent
          : '__custom__';
  const [selectedName, setSelectedName] = useState(initialPick);
  const [customComponent, setCustomComponent] = useState(hasKnownMatch ? '' : initialComponent);
  const [version, setVersion] = useState(initialVersion ?? '');
  const component = selectedName === '__custom__' ? customComponent : selectedName;
  const selectedRow = components.find((c) => c.name === component) ?? null;
  const [preparing, setPreparing] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const [plan, setPlan] = useState<{ view: PlanView; resolvedFromCluster: boolean } | null>(null);
  const [failure, showFailure] = useShownFailure();
  const prepareRead = useRead<PlatformFreezePrepared>();
  const discardIfReady = useDiscardReady();
  const alive = useRef(true);

  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  useEffect(() => {
    if (!alive.current || scope.gone()) return;
    if (prepareRead.state.status === 'failed') showFailure(prepareRead.state.error);
    else if (prepareRead.state.status === 'cancelled') {
      setRefusal('Preparation was cancelled before it completed.');
    }
  }, [prepareRead.state, scope, showFailure]);

  const handlePrepare = async () => {
    if (preparing) return;
    setRefusal(null);
    showFailure(null);
    setPreparing(true);
    const trimmedVer = version.trim();
    const form: PlatformFreezeForm = {
      target,
      component: component.trim(),
      version: trimmedVer === '' ? null : trimmedVer,
    };
    const prepared = await prepareRead.run(() => prepare(form), discardIfReady);
    setPreparing(false);
    if (prepared === null) return;
    if (!alive.current || scope.gone()) {
      discardIfReady(prepared);
      return;
    }
    if (prepared.prepare === 'platform_stack_missing') {
      setRefusal('PlatformStack apprafter-system/default was not found on this cluster.');
      return;
    }
    if (prepared.prepare === 'version_unknown') {
      setRefusal(
        `Could not determine the live version for component "${prepared.component}"; specify a version explicitly.`,
      );
      return;
    }
    if (prepared.prepare === 'invalid_input') {
      setRefusal(prepared.detail);
      return;
    }
    holdPlan(scope, prepared.plan.opId);
    setPlan({ view: prepared.plan, resolvedFromCluster: prepared.resolvedFromCluster });
  };

  if (plan !== null) {
    return (
      <PlanConfirm
        view={plan.view}
        title={`Freeze ${component.trim()}`}
        body={
          plan.resolvedFromCluster ? (
            <p style={{ margin: '0 0 10px' }}>
              Resolved version directly from the cluster report / Argo CD Application.
            </p>
          ) : undefined
        }
        confirmLabel="Freeze component"
        auth={auth}
        onDone={(res) => {
          setPlan(null);
          onDone(describeFreezeOutcome(res as unknown as PlatformFreezeExecuted));
          onClose();
        }}
        onFailed={(error, change) => {
          setPlan(null);
          showFailure(error, change);
        }}
        onClose={() => setPlan(null)}
      />
    );
  }

  if (failure !== null) {
    return (
      <Modal
        title={failure.change ?? 'Freeze component'}
        width={520}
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
      title="Freeze platform component"
      width={500}
      layer="form"
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose} disabled={preparing}>
            Cancel
          </Button>
          <Button variant="primary" onClick={() => void handlePrepare()} pending={preparing}>
            {preparing ? 'Preparing…' : 'Review freeze plan'}
          </Button>
        </>
      }
    >
      <div className="platform-modal-stack">
        {refusal !== null && (
          <AlertCallout tone="warn" title="Cannot prepare freeze" role="alert">
            {refusal}
          </AlertCallout>
        )}
        {components.length > 0 && (
          <div style={{ display: 'flex', flexDirection: 'column', gap: 6 }}>
            <label htmlFor={componentSelectId} style={{ fontSize: 12, color: 'var(--fg-muted)' }}>
              Component
            </label>
            <select
              id={componentSelectId}
              className="net-select"
              value={selectedName}
              onChange={(e) => {
                const next = e.target.value;
                setSelectedName(next);
                if (next !== '__custom__') {
                  const match = components.find((c) => c.name === next);
                  setVersion(match?.frozenAt ?? '');
                }
              }}
            >
              {components.map((c) => (
                <option key={c.name} value={c.name}>
                  {c.name}
                  {c.version ? ` · running ${c.version}` : ''}
                  {c.frozenAt ? ` (pinned ${c.frozenAt})` : ''}
                </option>
              ))}
              <option value="__custom__">Custom component…</option>
            </select>
          </div>
        )}
        {(selectedName === '__custom__' || components.length === 0) && (
          <TextField
            label="Component name"
            placeholder="cilium"
            value={customComponent}
            onChange={setCustomComponent}
          />
        )}
        {selectedRow !== null && (
          <div
            style={{
              display: 'flex',
              alignItems: 'center',
              justifyContent: 'space-between',
              gap: 8,
            }}
          >
            <span style={{ fontSize: 12, color: 'var(--fg-muted)' }}>
              Live version: <code>{selectedRow.version ?? 'unreported'}</code>
              {selectedRow.frozenAt !== null ? ` · pinned at ${selectedRow.frozenAt}` : ''}
            </span>
            {selectedRow.version !== null && (
              <Button
                size={26}
                variant="secondary"
                onClick={() => setVersion(selectedRow.version ?? '')}
              >
                {`Lock at running version (${selectedRow.version})`}
              </Button>
            )}
          </div>
        )}
        <TextField
          label="Version (optional)"
          placeholder="Leave blank to use live cluster version"
          value={version}
          onChange={setVersion}
          hint="If left blank, AppRafter resolves the running version from PlatformStack or Argo CD."
        />
      </div>
    </Modal>
  );
}

export function PlatformUnfreezeModal({
  target,
  component,
  prepare = opStartPlatformUnfreezePrepare,
  onDone,
  onClose,
}: {
  readonly target: string;
  readonly component: string;
  readonly prepare?: ((args: PlatformUnfreezeForm) => Promise<OpId>) | undefined;
  readonly onDone: (message: OutcomeMessage) => void;
  readonly onClose: () => void;
}): ReactNode {
  const scope = useScope();
  const { auth } = usePlatform();
  const [preparing, setPreparing] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const [plan, setPlan] = useState<{ view: PlanView; previousPin: string | null } | null>(null);
  const [failure, showFailure] = useShownFailure();
  const prepareRead = useRead<PlatformUnfreezePrepared>();
  const discardIfReady = useDiscardReady();
  const alive = useRef(true);

  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  useEffect(() => {
    if (!alive.current || scope.gone()) return;
    if (prepareRead.state.status === 'failed') showFailure(prepareRead.state.error);
    else if (prepareRead.state.status === 'cancelled') {
      setRefusal('Preparation was cancelled before it completed.');
    }
  }, [prepareRead.state, scope, showFailure]);

  const handlePrepare = async () => {
    if (preparing) return;
    setRefusal(null);
    showFailure(null);
    setPreparing(true);
    const prepared = await prepareRead.run(() => prepare({ target, component }), discardIfReady);
    setPreparing(false);
    if (prepared === null) return;
    if (!alive.current || scope.gone()) {
      discardIfReady(prepared);
      return;
    }
    if (prepared.prepare === 'platform_stack_missing') {
      setRefusal('PlatformStack apprafter-system/default was not found on this cluster.');
      return;
    }
    if (prepared.prepare === 'invalid_input') {
      setRefusal(prepared.detail);
      return;
    }
    holdPlan(scope, prepared.plan.opId);
    setPlan({ view: prepared.plan, previousPin: prepared.previousPin });
  };

  if (plan !== null) {
    return (
      <PlanConfirm
        view={plan.view}
        title={`Unfreeze ${component}`}
        body={
          plan.previousPin !== null ? (
            <p style={{ margin: '0 0 10px' }}>
              Currently pinned at <code>{plan.previousPin}</code>. Clearing the pin returns{' '}
              <code>{component}</code> to channel updates while keeping any enabled or values
              overrides.
            </p>
          ) : undefined
        }
        confirmLabel="Unfreeze component"
        auth={auth}
        onDone={(res) => {
          setPlan(null);
          onDone(describeUnfreezeOutcome(res as unknown as PlatformUnfreezeExecuted));
          onClose();
        }}
        onFailed={(error, change) => {
          setPlan(null);
          showFailure(error, change);
        }}
        onClose={() => setPlan(null)}
      />
    );
  }

  if (failure !== null) {
    return (
      <Modal
        title={failure.change ?? `Unfreeze ${component}`}
        width={520}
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
      title={`Unfreeze ${component}`}
      width={480}
      layer="form"
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose} disabled={preparing}>
            Cancel
          </Button>
          <Button variant="primary" onClick={() => void handlePrepare()} pending={preparing}>
            {preparing ? 'Preparing…' : 'Review unfreeze plan'}
          </Button>
        </>
      }
    >
      <div className="platform-modal-stack">
        {refusal !== null && (
          <AlertCallout tone="warn" title="Cannot prepare unfreeze" role="alert">
            {refusal}
          </AlertCallout>
        )}
        <p style={{ margin: 0 }}>
          Remove the pinned override for component <code>{component}</code> so it follows the
          platform stack channel again.
        </p>
      </div>
    </Modal>
  );
}

export function PlatformAutoscaleModal({
  target,
  currentMode,
  prepare = opStartPlatformAutoscaleSetPrepare,
  onDone,
  onClose,
}: {
  readonly target: string;
  readonly currentMode: string | null;
  readonly prepare?: ((args: PlatformAutoscaleSetForm) => Promise<OpId>) | undefined;
  readonly onDone: (message: OutcomeMessage) => void;
  readonly onClose: () => void;
}): ReactNode {
  const scope = useScope();
  const { auth } = usePlatform();
  const initial: AutoscaleMode =
    currentMode === 'up-only' || currentMode === 'off' ? currentMode : 'full';
  const [mode, setMode] = useState<AutoscaleMode>(initial);
  const [preparing, setPreparing] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const [plan, setPlan] = useState<PlanView | null>(null);
  const [failure, showFailure] = useShownFailure();
  const prepareRead = useRead<PlatformAutoscaleSetPrepared>();
  const discardIfReady = useDiscardReady();
  const alive = useRef(true);

  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  useEffect(() => {
    if (!alive.current || scope.gone()) return;
    if (prepareRead.state.status === 'failed') showFailure(prepareRead.state.error);
    else if (prepareRead.state.status === 'cancelled') {
      setRefusal('Preparation was cancelled before it completed.');
    }
  }, [prepareRead.state, scope, showFailure]);

  const handlePrepare = async () => {
    if (preparing) return;
    setRefusal(null);
    showFailure(null);
    setPreparing(true);
    const prepared = await prepareRead.run(() => prepare({ target, mode }), discardIfReady);
    setPreparing(false);
    if (prepared === null) return;
    if (!alive.current || scope.gone()) {
      discardIfReady(prepared);
      return;
    }
    if (prepared.prepare === 'platform_stack_missing') {
      setRefusal('PlatformStack apprafter-system/default was not found on this cluster.');
      return;
    }
    holdPlan(scope, prepared.plan.opId);
    setPlan(prepared.plan);
  };

  if (plan !== null) {
    return (
      <PlanConfirm
        view={plan}
        title={`Set autoscaling · ${mode}`}
        confirmLabel="Apply autoscale mode"
        auth={auth}
        onDone={(res) => {
          setPlan(null);
          onDone(describeAutoscaleOutcome(res as unknown as PlatformAutoscaleExecuted));
          onClose();
        }}
        onFailed={(error, change) => {
          setPlan(null);
          showFailure(error, change);
        }}
        onClose={() => setPlan(null)}
      />
    );
  }

  if (failure !== null) {
    return (
      <Modal
        title={failure.change ?? 'Set autoscaling'}
        width={520}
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
      title="Set platform autoscaling"
      width={500}
      layer="form"
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose} disabled={preparing}>
            Cancel
          </Button>
          <Button variant="primary" onClick={() => void handlePrepare()} pending={preparing}>
            {preparing ? 'Preparing…' : 'Review plan'}
          </Button>
        </>
      }
    >
      <div className="platform-modal-stack">
        {refusal !== null && (
          <AlertCallout tone="warn" title="Cannot prepare autoscale change" role="alert">
            {refusal}
          </AlertCallout>
        )}
        <div className="platform-radio-group" role="radiogroup" aria-label="Autoscale mode">
          {AUTOSCALE_MODES.map((entry) => (
            <label key={entry.value} className="platform-choice">
              <input
                type="radio"
                name="autoscale-mode"
                checked={mode === entry.value}
                onChange={() => setMode(entry.value)}
              />
              <span>
                <strong>{entry.label}</strong>
                <span className="platform-choice-sub">{entry.summary}</span>
              </span>
            </label>
          ))}
        </div>
      </div>
    </Modal>
  );
}

export function PlatformEnvModal({
  target,
  currentEnv,
  prepare = opStartPlatformEnvSetPrepare,
  onDone,
  onClose,
}: {
  readonly target: string;
  readonly currentEnv: string | null;
  readonly prepare?: ((args: PlatformEnvSetForm) => Promise<OpId>) | undefined;
  readonly onDone: (message: OutcomeMessage) => void;
  readonly onClose: () => void;
}): ReactNode {
  const scope = useScope();
  const { auth } = usePlatform();
  const [env, setEnv] = useState(currentEnv ?? '');
  const [preparing, setPreparing] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const [plan, setPlan] = useState<PlanView | null>(null);
  const [failure, showFailure] = useShownFailure();
  const prepareRead = useRead<PlatformEnvSetPrepared>();
  const discardIfReady = useDiscardReady();
  const alive = useRef(true);

  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  useEffect(() => {
    if (!alive.current || scope.gone()) return;
    if (prepareRead.state.status === 'failed') showFailure(prepareRead.state.error);
    else if (prepareRead.state.status === 'cancelled') {
      setRefusal('Preparation was cancelled before it completed.');
    }
  }, [prepareRead.state, scope, showFailure]);

  const handlePrepare = async () => {
    if (preparing) return;
    setRefusal(null);
    showFailure(null);
    setPreparing(true);
    const prepared = await prepareRead.run(() => prepare({ target, env }), discardIfReady);
    setPreparing(false);
    if (prepared === null) return;
    if (!alive.current || scope.gone()) {
      discardIfReady(prepared);
      return;
    }
    if (prepared.prepare === 'platform_stack_missing') {
      setRefusal('PlatformStack apprafter-system/default was not found on this cluster.');
      return;
    }
    if (prepared.prepare === 'invalid_input') {
      setRefusal(prepared.detail);
      return;
    }
    holdPlan(scope, prepared.plan.opId);
    setPlan(prepared.plan);
  };

  if (plan !== null) {
    return (
      <PlanConfirm
        view={plan}
        title={`Set default environment · ${env.trim()}`}
        confirmLabel="Apply default environment"
        auth={auth}
        onDone={(res) => {
          setPlan(null);
          onDone(describeEnvOutcome(res as unknown as PlatformEnvExecuted));
          onClose();
        }}
        onFailed={(error, change) => {
          setPlan(null);
          showFailure(error, change);
        }}
        onClose={() => setPlan(null)}
      />
    );
  }

  if (failure !== null) {
    return (
      <Modal
        title={failure.change ?? 'Set default environment'}
        width={520}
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
      title="Set default environment"
      width={480}
      layer="form"
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose} disabled={preparing}>
            Cancel
          </Button>
          <Button variant="primary" onClick={() => void handlePrepare()} pending={preparing}>
            {preparing ? 'Preparing…' : 'Review plan'}
          </Button>
        </>
      }
    >
      <div className="platform-modal-stack">
        {refusal !== null && (
          <AlertCallout tone="warn" title="Cannot prepare environment change" role="alert">
            {refusal}
          </AlertCallout>
        )}
        <TextField
          label="Default environment"
          placeholder="production"
          value={env}
          onChange={setEnv}
          hint="Updates spec.defaultEnvironment on PlatformStack/default."
        />
      </div>
    </Modal>
  );
}

export function PlatformRescueModal({
  target,
  prepare = opStartPlatformRescuePrepare,
  onDone,
  onClose,
}: {
  readonly target: string;
  readonly prepare?: ((args: PlatformRescueForm) => Promise<OpId>) | undefined;
  readonly onDone: (message: OutcomeMessage) => void;
  readonly onClose: () => void;
}): ReactNode {
  const scope = useScope();
  const { auth } = usePlatform();
  const [preparing, setPreparing] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const [plan, setPlan] = useState<PlanView | null>(null);
  const [failure, showFailure] = useShownFailure();
  const prepareRead = useRead<PlatformRescuePrepared>();
  const discardIfReady = useDiscardReady();
  const alive = useRef(true);

  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  useEffect(() => {
    if (!alive.current || scope.gone()) return;
    if (prepareRead.state.status === 'failed') showFailure(prepareRead.state.error);
    else if (prepareRead.state.status === 'cancelled') {
      setRefusal('Preparation was cancelled before it completed.');
    }
  }, [prepareRead.state, scope, showFailure]);

  const handlePrepare = async () => {
    if (preparing) return;
    setRefusal(null);
    showFailure(null);
    setPreparing(true);
    const prepared = await prepareRead.run(() => prepare({ target }), discardIfReady);
    setPreparing(false);
    if (prepared === null) return;
    if (!alive.current || scope.gone()) {
      discardIfReady(prepared);
      return;
    }
    holdPlan(scope, prepared.plan.opId);
    setPlan(prepared.plan);
  };

  if (plan !== null) {
    return (
      <PlanConfirm
        view={plan}
        title={`Rescue platform · ${target}`}
        confirmLabel="Confirm platform rescue"
        auth={auth}
        onDone={(res) => {
          setPlan(null);
          onDone(describeRescueOutcome(res as unknown as RescueExecuted));
          onClose();
        }}
        onFailed={(error, change) => {
          setPlan(null);
          showFailure(error, change);
        }}
        onClose={() => setPlan(null)}
      />
    );
  }

  if (failure !== null) {
    return (
      <Modal
        title={failure.change ?? 'Rescue platform'}
        width={520}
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
      title={`Rescue platform control plane · ${target}`}
      width={540}
      layer="form"
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose} disabled={preparing}>
            Cancel
          </Button>
          <Button variant="danger" onClick={() => void handlePrepare()} pending={preparing}>
            {preparing ? 'Preparing…' : 'Review rescue plan'}
          </Button>
        </>
      }
    >
      <div className="platform-modal-stack">
        {refusal !== null && (
          <AlertCallout tone="warn" title="Cannot prepare rescue" role="alert">
            {refusal}
          </AlertCallout>
        )}
        <AlertCallout tone="warn" title="Disruptive control-plane recovery">
          Re-bootstraps Cilium, Argo CD, AppProjects, the root platform Application, and
          PlatformStack/default. All AppRafter-managed Applications will temporarily lose their
          Sync/Healthy state for a few reconcile cycles. Running this requires an OS confirmation
          gesture.
        </AlertCallout>
      </div>
    </Modal>
  );
}
