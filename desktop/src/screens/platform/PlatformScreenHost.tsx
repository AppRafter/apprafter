// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Interactive host wrapper around PlatformScreen (D.10 / WI-1203):
// wires Check updates (upstream recheck), Upgrade, Freeze/Unfreeze, Autoscale,
// Default environment, and destructive Rescue over Desktop IPC and PlanConfirm.
import { type ReactNode, useEffect, useRef, useState } from 'react';
import { AlertCallout } from '../../components/AlertCallout';
import { Button } from '../../components/Button';
import { ErrorPanel } from '../../components/ErrorPanel';
import * as api from '../../ipc/api';
import type { OpId } from '../../ipc/generated/OpId';
import type { PlatformAutoscaleSetForm } from '../../ipc/generated/PlatformAutoscaleSetForm';
import type { PlatformEnvSetForm } from '../../ipc/generated/PlatformEnvSetForm';
import type { PlatformFreezeForm } from '../../ipc/generated/PlatformFreezeForm';
import type { PlatformRecheckArgs } from '../../ipc/generated/PlatformRecheckArgs';
import type { PlatformRecheckExecuted } from '../../ipc/generated/PlatformRecheckExecuted';
import type { PlatformRescueForm } from '../../ipc/generated/PlatformRescueForm';
import type { PlatformUnfreezeForm } from '../../ipc/generated/PlatformUnfreezeForm';
import type { PlatformUpgradeForm } from '../../ipc/generated/PlatformUpgradeForm';
import { useRead } from '../../state/read';
import { useScope } from '../../state/scope';
import {
  PlatformAutoscaleModal,
  PlatformEnvModal,
  PlatformFreezeModal,
  PlatformRescueModal,
  PlatformUnfreezeModal,
  PlatformUpgradeModal,
} from './PlatformModals';
import { PlatformScreen, type PlatformScreenProps } from './PlatformScreen';
import { describeRecheckOutcome, type OutcomeMessage } from './platformCopy';

type ActiveModal =
  | {
      readonly kind: 'upgrade';
      readonly strategy?: 'channel' | 'pin' | undefined;
      readonly version?: string | undefined;
    }
  | {
      readonly kind: 'freeze';
      readonly component: string;
      readonly version?: string | null | undefined;
    }
  | { readonly kind: 'unfreeze'; readonly component: string }
  | { readonly kind: 'autoscale' }
  | { readonly kind: 'env' }
  | { readonly kind: 'rescue' }
  | null;

export interface PlatformScreenHostProps extends Omit<PlatformScreenProps, 'mutations'> {
  readonly onRefreshPlatform: () => void;
  readonly startRecheck?: (args: PlatformRecheckArgs) => Promise<OpId>;
  readonly prepareUpgrade?: (args: PlatformUpgradeForm) => Promise<OpId>;
  readonly prepareFreeze?: (args: PlatformFreezeForm) => Promise<OpId>;
  readonly prepareUnfreeze?: (args: PlatformUnfreezeForm) => Promise<OpId>;
  readonly prepareRescue?: (args: PlatformRescueForm) => Promise<OpId>;
  readonly prepareAutoscale?: (args: PlatformAutoscaleSetForm) => Promise<OpId>;
  readonly prepareEnv?: (args: PlatformEnvSetForm) => Promise<OpId>;
}

export function PlatformScreenHost({
  onRefreshPlatform,
  startRecheck = api.opStartPlatformRecheck,
  prepareUpgrade,
  prepareFreeze,
  prepareUnfreeze,
  prepareRescue,
  prepareAutoscale,
  prepareEnv,
  ...screenProps
}: PlatformScreenHostProps): ReactNode {
  const scope = useScope();
  const recheckRead = useRead<PlatformRecheckExecuted>();
  const [modal, setModal] = useState<ActiveModal>(null);
  const [outcome, setOutcome] = useState<OutcomeMessage | null>(null);
  const [rechecking, setRechecking] = useState(false);
  const alive = useRef(true);

  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  const stack =
    screenProps.read.status === 'ready' &&
    screenProps.read.value.reach.status === 'reached' &&
    screenProps.read.value.report !== null
      ? screenProps.read.value.report.stack
      : null;

  const handleDone = (message: OutcomeMessage) => {
    setOutcome(message);
    onRefreshPlatform();
  };

  const handleCheckUpdates = async () => {
    if (rechecking) return;
    setRechecking(true);
    setOutcome(null);
    const result = await recheckRead.run(() => startRecheck({ target: screenProps.target }));
    setRechecking(false);
    if (!alive.current || scope.gone() || result === null) return;
    handleDone(describeRecheckOutcome(result));
  };

  const recheckFailure = recheckRead.state.status === 'failed' ? recheckRead.state.error : null;

  const banner = (
    <>
      {recheckFailure !== null && <ErrorPanel error={recheckFailure} />}
      {outcome !== null && (
        <AlertCallout
          tone={outcome.tone}
          title={outcome.title}
          actions={
            <Button size={26} variant="ghost" onClick={() => setOutcome(null)}>
              Dismiss
            </Button>
          }
        >
          {outcome.detail}
        </AlertCallout>
      )}
    </>
  );

  const knownVersions = (() => {
    if (stack === null) return [] as readonly { readonly version: string; readonly tag: string }[];
    const seen = new Set<string>();
    const out: { readonly version: string; readonly tag: string }[] = [];
    const push = (ver: string | null | undefined, tag: string) => {
      const trimmed = ver?.trim();
      if (!trimmed || seen.has(trimmed)) return;
      seen.add(trimmed);
      out.push({ version: trimmed, tag });
    };
    push(stack.view.versions.available, 'available');
    push(stack.view.versions.current, 'current');
    push(stack.pin, 'pinned');
    for (const h of stack.history) {
      push(h.version, h.outcome);
    }
    return out;
  })();

  return (
    <>
      <PlatformScreen
        {...screenProps}
        mutations={{
          rechecking,
          banner: recheckFailure !== null || outcome !== null ? banner : undefined,
          onCheckUpdates: () => void handleCheckUpdates(),
          onOpenUpgrade: (opts) =>
            setModal({
              kind: 'upgrade',
              ...(opts?.strategy !== undefined ? { strategy: opts.strategy } : {}),
              ...(opts?.version !== undefined ? { version: opts.version } : {}),
            }),
          onOpenRescue: () => setModal({ kind: 'rescue' }),
          onOpenAutoscale: () => setModal({ kind: 'autoscale' }),
          onOpenEnv: () => setModal({ kind: 'env' }),
          onOpenFreeze: (component, version) =>
            setModal({
              kind: 'freeze',
              component,
              ...(version !== undefined ? { version } : {}),
            }),
          onOpenUnfreeze: (component) => setModal({ kind: 'unfreeze', component }),
        }}
      />
      {modal?.kind === 'upgrade' && (
        <PlatformUpgradeModal
          target={screenProps.target}
          currentPin={stack?.pin ?? null}
          initialStrategy={modal.strategy}
          initialVersion={modal.version}
          knownVersions={knownVersions}
          prepare={prepareUpgrade}
          onDone={handleDone}
          onClose={() => setModal(null)}
        />
      )}
      {modal?.kind === 'freeze' && (
        <PlatformFreezeModal
          target={screenProps.target}
          initialComponent={modal.component}
          initialVersion={modal.version}
          components={stack?.components.rows ?? []}
          prepare={prepareFreeze}
          onDone={handleDone}
          onClose={() => setModal(null)}
        />
      )}
      {modal?.kind === 'unfreeze' && (
        <PlatformUnfreezeModal
          target={screenProps.target}
          component={modal.component}
          prepare={prepareUnfreeze}
          onDone={handleDone}
          onClose={() => setModal(null)}
        />
      )}
      {modal?.kind === 'autoscale' && (
        <PlatformAutoscaleModal
          target={screenProps.target}
          currentMode={stack?.defaults.autoscale ?? null}
          prepare={prepareAutoscale}
          onDone={handleDone}
          onClose={() => setModal(null)}
        />
      )}
      {modal?.kind === 'env' && (
        <PlatformEnvModal
          target={screenProps.target}
          currentEnv={stack?.defaults.defaultEnvironment ?? null}
          prepare={prepareEnv}
          onDone={handleDone}
          onClose={() => setModal(null)}
        />
      )}
      {modal?.kind === 'rescue' && (
        <PlatformRescueModal
          target={screenProps.target}
          prepare={prepareRescue}
          onDone={handleDone}
          onClose={() => setModal(null)}
        />
      )}
    </>
  );
}
