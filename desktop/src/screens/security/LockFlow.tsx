// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The store lock's flows (D.4a §3.14; D.4b-g1/g2): Protect, Finish, Stop protecting, Add slot,
// and Remove slot, over the IPC calls inside app overlays (outside <Activity>, GOTCHA-158).
import { useQueryClient } from '@tanstack/react-query';
import { useEffect, useRef, useState } from 'react';
import { ErrorPanel } from '../../components/ErrorPanel';
import { Modal } from '../../components/Modal';
import { PlanConfirm } from '../../components/PlanConfirm';
import { useToast } from '../../components/Toast';
import * as api from '../../ipc/api';
import { uiErrorOf } from '../../ipc/api';
import type { LockOnWays } from '../../ipc/generated/LockOnWays';
import type { PlanView } from '../../ipc/generated/PlanView';
import type { SlotView } from '../../ipc/generated/SlotView';
import type { UiError } from '../../ipc/generated/UiError';
import { holdPlan } from '../../ipc/heldPlans';
import { rereadLock } from '../../state/lockInfo';
import {
  PROTECT_TITLE,
  type ProtectAction,
  REMOVE_SLOT_KEEPS,
  REMOVE_SLOT_TITLE,
  removeSlotConfirmTitle,
  STOP_TITLE,
  slotRemovedSummary,
  stopOutcome,
  stoppedSummary,
  typedSlotKinds,
} from '../../state/lockText';
import { usePlatform } from '../../state/platform';
import { useScope } from '../../state/scope';
import { useShownFailure } from '../../state/shownFailure';
import { AddSlotDialog } from './AddSlotDialog';
import { FinishProtectDialog } from './FinishProtectDialog';
import { ProtectDialog } from './ProtectDialog';
import { StopProtectingDialog } from './StopProtectingDialog';
import { type AddableSlotKind, everydayKindOf } from './ways';

export interface LockFlowProps {
  readonly action: ProtectAction;
  readonly onClose: () => void;
}

/**
 * The flow `action` opens: Protect (with `lock_on_ways`), Finish (with the store's everyday slot
 * kind), Stop protecting, or the finish of an interrupted one.
 */
export function LockFlow({ action, onClose }: LockFlowProps) {
  const info = usePlatform();
  const client = useQueryClient();
  const done = () => rereadLock(client);
  const { mode, protected: vault, store, slots, onlyRecoveryHere } = info.secrets;
  const storeKinds = typedSlotKinds(slots, onlyRecoveryHere);
  if (action === 'protect' || (action === 'finish' && mode === 'locking' && !vault)) {
    return (
      <ProtectFlow store={store} restart={action === 'finish'} onDone={done} onClose={onClose} />
    );
  }
  if (action === 'finish' && mode === 'locking') {
    const everydayKind = everydayKindOf(slots.map((kind) => ({ kind })));
    return (
      <FinishProtectDialog
        store={store}
        auth={info.auth}
        everydayKind={everydayKind}
        storeKinds={storeKinds}
        plan={api.opPlanLockFinish}
        onDone={done}
        onClose={onClose}
      />
    );
  }
  return <StopFlow finishing={action === 'finish'} onDone={done} onClose={onClose} />;
}

/** Loads `lock_on_ways` once before mounting `ProtectDialog`, so How it opens never flickers. */
function ProtectFlow({
  store,
  restart,
  onDone,
  onClose,
}: {
  store: string;
  restart: boolean;
  onDone: () => void;
  onClose: () => void;
}) {
  const [ways, setWays] = useState<LockOnWays | null | undefined>(undefined);
  const [error, setError] = useState<UiError | null>(null);
  const asked = useRef(false);
  useEffect(() => {
    if (asked.current) return;
    asked.current = true;
    api.lockOnWays().then(
      (got) => setWays(got ?? null),
      (reason: unknown) => setError(uiErrorOf(reason)),
    );
  }, []);
  if (error !== null) {
    return (
      <Modal title={PROTECT_TITLE} width={520} onClose={onClose}>
        <ErrorPanel error={error} />
      </Modal>
    );
  }
  if (ways === undefined) return null;
  return (
    <ProtectDialog
      store={store}
      restart={restart}
      {...(ways !== null && { ways })}
      plan={(way, secret, timeoutMinutes) => api.opPlanLockOn(way, secret, timeoutMinutes ?? null)}
      keySaved={api.opRecoveryKeySaved}
      confirmKey={api.opConfirmRecoveryKey}
      copyKey={api.copyRecoveryKey}
      onDone={onDone}
      onClose={onClose}
    />
  );
}

/** Add a way to open secrets (`lock slot add`, D.4b-g2). */
export function AddSlotFlow({
  slots,
  initialKind,
  onDone,
  onClose,
}: {
  readonly slots: readonly SlotView[];
  readonly initialKind?: AddableSlotKind;
  readonly onDone: () => void;
  readonly onClose: () => void;
}) {
  const info = usePlatform();
  return (
    <AddSlotDialog
      os={info.os}
      slots={slots}
      onlyRecoveryHere={info.secrets.onlyRecoveryHere}
      auth={info.auth}
      {...(initialKind !== undefined && { initialKind })}
      plan={api.opPlanSlotAdd}
      supplyMaterial={api.opSlotMaterial}
      onDone={onDone}
      onClose={onClose}
    />
  );
}

/**
 * Stop protecting: its plan asked once, held by its overlay's scope, confirmed with a fresh
 * store secret naming the typed kinds.
 */
function StopFlow({
  finishing,
  onDone,
  onClose,
}: {
  finishing: boolean;
  onDone: () => void;
  onClose: () => void;
}) {
  const scope = useScope();
  const info = usePlatform();
  const toast = useToast();
  const storeKinds = typedSlotKinds(info.secrets.slots, info.secrets.onlyRecoveryHere);
  const [view, setView] = useState<PlanView | null>(null);
  const [needsKey, setNeedsKey] = useState(false);
  const [failure, showFailure] = useShownFailure();
  const failed = useRef(false);
  const asked = useRef(false);
  useEffect(() => {
    if (asked.current) return;
    asked.current = true;
    api.opPlanLockOff().then(
      ({ plan, needsKey: usesKey }) => {
        if (scope.gone()) {
          api.opDiscard(plan.opId).catch((e: unknown) => console.error('op_discard failed:', e));
          return;
        }
        holdPlan(scope, plan.opId);
        setNeedsKey(usesKey);
        setView(plan);
      },
      (reason: unknown) => showFailure(uiErrorOf(reason)),
    );
  }, [scope, showFailure]);
  if (failure !== null) {
    return (
      <Modal title={STOP_TITLE} width={520} onClose={onClose}>
        <ErrorPanel error={failure.error} />
      </Modal>
    );
  }
  if (view === null) return null;
  return (
    <StopProtectingDialog
      view={view}
      needsKey={needsKey}
      finishing={finishing}
      auth={info.auth}
      storeKinds={storeKinds}
      onDone={(result) => {
        toast({ message: stoppedSummary(stopOutcome(result)), end: 'done' });
        onDone();
      }}
      onFailed={(error, change) => {
        failed.current = true;
        showFailure(error, change);
        onDone();
      }}
      onClose={() => {
        if (!failed.current) onClose();
      }}
    />
  );
}

/** Remove one way to open secrets: destructive confirm with a fresh store secret (D.4b-g1a/b). */
export function RemoveSlotFlow({
  slot,
  onDone,
  onClose,
}: {
  readonly slot: SlotView;
  readonly onDone: () => void;
  readonly onClose: () => void;
}) {
  const scope = useScope();
  const info = usePlatform();
  const toast = useToast();
  const storeKinds = typedSlotKinds(info.secrets.slots, info.secrets.onlyRecoveryHere);
  const [view, setView] = useState<PlanView | null>(null);
  const [failure, showFailure] = useShownFailure();
  const failed = useRef(false);
  const asked = useRef(false);
  const given = slot.id ?? slot.kind;
  useEffect(() => {
    if (asked.current) return;
    asked.current = true;
    api.opPlanSlotRemove(given).then(
      (plan) => {
        if (scope.gone()) {
          api.opDiscard(plan.opId).catch((e: unknown) => console.error('op_discard failed:', e));
          return;
        }
        holdPlan(scope, plan.opId);
        setView(plan);
      },
      (reason: unknown) => showFailure(uiErrorOf(reason)),
    );
  }, [given, scope, showFailure]);
  if (failure !== null) {
    return (
      <Modal title={REMOVE_SLOT_TITLE} width={520} onClose={onClose}>
        <ErrorPanel error={failure.error} />
      </Modal>
    );
  }
  if (view === null) return null;
  return (
    <PlanConfirm
      view={view}
      title={removeSlotConfirmTitle(slot)}
      body={<p className="lock-notes">{REMOVE_SLOT_KEEPS}</p>}
      confirmLabel="Remove"
      auth={info.auth}
      storeKinds={storeKinds}
      onDone={(result) => {
        toast({ message: slotRemovedSummary(result), end: 'done' });
        onDone();
      }}
      onFailed={(error, change) => {
        failed.current = true;
        showFailure(error, change);
        onDone();
      }}
      onClose={() => {
        if (!failed.current) onClose();
      }}
    />
  );
}
