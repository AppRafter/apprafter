// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The key change's flow: Replace keys…, New recovery key…, and the key change panel's Finish… on
// the IPC calls as an overlay under a scope its close and the app lock end.
import { useQueryClient } from '@tanstack/react-query';
import { useEffect, useRef, useState } from 'react';
import { ErrorPanel } from '../../components/ErrorPanel';
import { Modal } from '../../components/Modal';
import * as api from '../../ipc/api';
import { uiErrorOf } from '../../ipc/api';
import type { RotatePlan } from '../../ipc/generated/RotatePlan';
import { holdPlan } from '../../ipc/heldPlans';
import {
  type KeyChangeAction,
  NOTHING_TO_FINISH_NOW,
  OPENED_TITLE,
} from '../../state/keyChangeText';
import { rereadLock } from '../../state/lockInfo';
import { usePlatform } from '../../state/platform';
import { useScope } from '../../state/scope';
import { useShownFailure } from '../../state/shownFailure';
import { RotateDialog } from './RotateDialog';

export interface KeyChangeFlowProps {
  readonly action: KeyChangeAction;
  readonly onClose: () => void;
}

export function KeyChangeFlow({ action, onClose }: KeyChangeFlowProps) {
  const info = usePlatform();
  const client = useQueryClient();
  const scope = useScope();
  const [plan, setPlan] = useState<RotatePlan | null>(null);
  const [nothing, setNothing] = useState(false);
  const [failure, showFailure] = useShownFailure();
  const asked = useRef(false);
  useEffect(() => {
    if (asked.current) return;
    asked.current = true;
    const planned = action === 'recovery' ? api.opPlanRecovery() : api.opPlanRekey();
    planned.then(
      (got) => {
        if (scope.gone()) {
          api
            .opDiscard(got.plan.opId)
            .catch((e: unknown) => console.error('op_discard failed:', e));
          return;
        }
        if (action === 'finish' && !got.finishing) {
          api
            .opDiscard(got.plan.opId)
            .catch((e: unknown) => console.error('op_discard failed:', e));
          rereadLock(client);
          setNothing(true);
          return;
        }
        holdPlan(scope, got.plan.opId);
        setPlan(got);
      },
      (reason: unknown) => showFailure(uiErrorOf(reason)),
    );
  }, [action, client, scope, showFailure]);
  if (nothing) {
    return (
      <Modal title={OPENED_TITLE.finish} width={520} onClose={onClose}>
        <p>{NOTHING_TO_FINISH_NOW}</p>
      </Modal>
    );
  }
  if (failure !== null) {
    return (
      <Modal title={OPENED_TITLE[action]} width={520} onClose={onClose}>
        <ErrorPanel error={failure.error} />
      </Modal>
    );
  }
  if (plan === null) return null;
  return (
    <RotateDialog
      opened={action}
      store={info.secrets.store}
      slots={info.secrets.slots}
      plan={plan}
      open={api.opKeyChangeOpen}
      answer={api.opKeyChangeAnswer}
      copyKey={api.copyRecoveryKey}
      keySaved={api.opRecoveryKeySaved}
      onDone={() => rereadLock(client)}
      onClose={onClose}
    />
  );
}
