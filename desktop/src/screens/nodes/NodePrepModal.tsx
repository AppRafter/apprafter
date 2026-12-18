// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Modal flow for D.12 `node prep`: prepares host reservation + conditional NoSwap plan,
// surfaces typed NoNodePrep refusals, confirms via PlanConfirm, and reports NodePrepExecuted.
import { useEffect, useRef, useState } from 'react';
import { AlertCallout } from '../../components/AlertCallout';
import { Button } from '../../components/Button';
import { ErrorPanel } from '../../components/ErrorPanel';
import { Modal } from '../../components/Modal';
import { PlanConfirm } from '../../components/PlanConfirm';
import * as api from '../../ipc/api';
import type { NodePrepExecuted } from '../../ipc/generated/NodePrepExecuted';
import type { NodePrepPrepared } from '../../ipc/generated/NodePrepPrepared';
import type { NoNodePrep } from '../../ipc/generated/NoNodePrep';
import type { PlanView } from '../../ipc/generated/PlanView';
import { holdPlan } from '../../ipc/heldPlans';
import { type OnFailed, OperationFailed, reportUnlessLocked } from '../../ipc/plans';
import { usePlatform } from '../../state/platform';
import { useRead } from '../../state/read';
import { useScope } from '../../state/scope';

function noNodePrepMessage(why: NoNodePrep): string {
  switch (why.why) {
    case 'not_provisioned':
      return `Target \`${why.target}\` is not provisioned yet.`;
    case 'server_missing':
      return `Hetzner Cloud server ${why.serverId} for \`${why.target}\` was not found.`;
    case 'no_public_ipv4':
      return `Target \`${why.target}\` server has no public IPv4 address for SSH.`;
    case 'missing_credentials':
      return `Target \`${why.target}\` has no stored Hetzner Cloud token.`;
  }
}

export function describeNodePrepOutcome(res: NodePrepExecuted): string {
  switch (res.outcome) {
    case 'completed':
      return res.swapAlreadyActive
        ? `Prepared node ${res.host} (reservations applied; swap already active).`
        : res.swapApplied
          ? `Prepared node ${res.host} (reservations applied and swap enabled).`
          : `Prepared node ${res.host} (reservations applied).`;
    case 'reservations_only':
      return `Applied reservations on ${res.host}: ${res.reason}`;
    case 'rolled_back':
      return res.swapoffSucceeded
        ? `Node prep rolled back safely on ${res.host}.`
        : `Node prep partially rolled back on ${res.host} (swap left active; see runbook).`;
  }
}

export function NodePrepModal({
  target,
  onDone,
  onFailed,
  onClose,
}: {
  readonly target: string;
  readonly onDone: (summary: string) => void;
  readonly onFailed: OnFailed;
  readonly onClose: () => void;
}) {
  const scope = useScope();
  const { auth } = usePlatform();
  const [refusal, setRefusal] = useState<string | null>(null);
  const [plan, setPlan] = useState<PlanView | null>(null);
  const [preparing, setPreparing] = useState(true);
  const prepareRead = useRead<NodePrepPrepared>();
  const runPrepareRef = useRef(prepareRead.run);
  runPrepareRef.current = prepareRead.run;
  const onFailedRef = useRef(onFailed);
  onFailedRef.current = onFailed;
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;

  useEffect(() => {
    let active = true;
    const discard = (p: NodePrepPrepared) => {
      if (p.prepare !== 'ready') return;
      api.opDiscard(p.plan.opId).catch(reportUnlessLocked(`op_discard ${p.plan.opId}`));
    };
    void (async () => {
      try {
        const res = await runPrepareRef.current(
          () => api.opStartNodePrepPrepare({ target }),
          discard,
        );
        if (!active || res === null || scope.gone()) {
          if (res !== null) discard(res);
          return;
        }
        if (res.prepare === 'refused') {
          setRefusal(noNodePrepMessage(res.why));
          return;
        }
        holdPlan(scope, res.plan.opId);
        setPlan(res.plan);
      } catch (reason) {
        if (active && !scope.gone()) {
          onFailedRef.current(
            reason instanceof OperationFailed ? reason.error : api.uiErrorOf(reason),
            'Prepare node',
          );
          onCloseRef.current();
        }
      } finally {
        if (active) setPreparing(false);
      }
    })();
    return () => {
      active = false;
    };
  }, [scope, target]);

  if (plan !== null) {
    return (
      <PlanConfirm
        view={plan}
        title={`Prepare node · ${target}`}
        confirmLabel="Prepare node"
        body={
          <AlertCallout tone="info" title="Node reservations & swap retrofit">
            Applies k3s memory/CPU reservations and conditionally provisions NoSwap swapfile if
            Kubernetes &gt;= 1.34 and cgroup v2 are present. Rolls back atomically on failure.
          </AlertCallout>
        }
        auth={auth}
        onDone={(res) => {
          onDone(describeNodePrepOutcome(res as unknown as NodePrepExecuted));
          onClose();
        }}
        onFailed={onFailed}
        onClose={onClose}
      />
    );
  }

  return (
    <Modal
      title={`Preparing node · ${target}`}
      width={460}
      onClose={onClose}
      footer={<Button onClick={onClose}>Close</Button>}
    >
      {preparing ? (
        <p className="card-note">Inspecting node readiness and building preparation plan…</p>
      ) : refusal !== null ? (
        <ErrorPanel error={{ code: null, message: refusal, help: null, causes: [], fields: {} }} />
      ) : null}
    </Modal>
  );
}
