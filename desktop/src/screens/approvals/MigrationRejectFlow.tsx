// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Platform-scope MigrationPlan rejection owner (D.7, WI-1182): prepares one exact
// target + namespace + name review via `op_start_migration_reject_prepare`, shows the
// complete native-held detail beside any drift warning before OS confirmation, and
// confirms ONCE through PlanConfirm (`gesture: 'os'`) without optimistic mutation or retry.
import { type ReactNode, useCallback, useEffect, useRef, useState } from 'react';
import { AlertCallout } from '../../components/AlertCallout';
import { Button } from '../../components/Button';
import { type DataColumn, DataTable, type SortState } from '../../components/DataTable';
import { ErrorPanel } from '../../components/ErrorPanel';
import { Modal } from '../../components/Modal';
import { PlanConfirm } from '../../components/PlanConfirm';
import { StatusPill } from '../../components/StatusPill';
import { opDiscard, opStartMigrationRejectPrepare } from '../../ipc/api';
import { CORE_ERROR_CODES } from '../../ipc/generated/core-errors';
import type { MigrationPlanDetail } from '../../ipc/generated/MigrationPlanDetail';
import type { MigrationRejectExecuted } from '../../ipc/generated/MigrationRejectExecuted';
import type { MigrationRejectForm } from '../../ipc/generated/MigrationRejectForm';
import type { MigrationRejectionFact } from '../../ipc/generated/MigrationRejectionFact';
import type { MigrationRejectPrepared } from '../../ipc/generated/MigrationRejectPrepared';
import type { NoMigrationRejection } from '../../ipc/generated/NoMigrationRejection';
import type { NoMigrationRejectionExecution } from '../../ipc/generated/NoMigrationRejectionExecution';
import type { OpId } from '../../ipc/generated/OpId';
import type { PlanView } from '../../ipc/generated/PlanView';
import type { JsonValue } from '../../ipc/generated/serde_json/JsonValue';
import type { UiError } from '../../ipc/generated/UiError';
import { holdPlan } from '../../ipc/heldPlans';
import { reportUnlessLocked } from '../../ipc/plans';
import { usePlatform } from '../../state/platform';
import { useRead } from '../../state/read';
import { useScope } from '../../state/scope';
import { useShownFailure } from '../../state/shownFailure';
import { plainError } from '../apps/add/words';
import { ChangesTable, HashFact, platformRejectEffect, ValueCell } from './PlanDetailScreen';
import {
  detailChanged,
  noRejectionExecutionLine,
  preparedRejectRefusalLine,
  rejectionFactWords,
} from './words';

export interface MigrationRejectFlowProps {
  readonly target: string;
  readonly namespace: string;
  readonly name: string;
  readonly viewedDetail: MigrationPlanDetail;
  readonly onRan?: (() => void) | undefined;
  readonly onCheckStatus: () => void;
  readonly onClose: () => void;
  readonly prepare?: ((form: MigrationRejectForm) => Promise<OpId>) | undefined;
}

type RunOutcome = MigrationRejectExecuted | { readonly reject: 'unreadable' };

const isRecord = (v: unknown): v is Record<string, unknown> =>
  v !== null && typeof v === 'object' && !Array.isArray(v);

const optionalString = (v: unknown): boolean => v === undefined || typeof v === 'string';

function isNoMigrationRejection(v: unknown): v is NoMigrationRejection {
  if (!isRecord(v) || typeof v.why !== 'string') return false;
  if (typeof v.namespace !== 'string' || typeof v.name !== 'string') return false;
  if (v.why === 'missing' || v.why === 'unholdable_identity') return true;
  if (v.why === 'not_pending') return optionalString(v.observed);
  if (v.why === 'unsupported_scope') return optionalString(v.observedScope);
  return false;
}

function isExecutionRefusal(v: unknown): v is NoMigrationRejectionExecution {
  if (!isRecord(v) || typeof v.refused !== 'string') return false;
  if (v.refused === 'wrong_target') {
    return typeof v.expected === 'string' && typeof v.carried === 'string';
  }
  if (v.refused === 'review_refused') return isNoMigrationRejection(v.why);
  if (v.refused === 'no_longer_as_reviewed') {
    return typeof v.namespace === 'string' && typeof v.name === 'string';
  }
  return false;
}

function isRejectionFact(v: unknown): v is MigrationRejectionFact {
  if (!isRecord(v) || typeof v.rejection !== 'string') return false;
  switch (v.rejection) {
    case 'recorded':
    case 'conflict':
    case 'not_attempted':
      return true;
    case 'refused':
      return typeof v.kind === 'string';
    case 'unknown':
      return optionalString(v.observedPhase);
    default:
      return false;
  }
}

/** Validates raw op_execute JSON against MigrationRejectExecuted without trusting arbitrary wire JSON. */
export function outcomeOf(result: JsonValue): RunOutcome {
  if (isRecord(result)) {
    if (result.reject === 'refused' && isExecutionRefusal(result.why)) {
      return result as MigrationRejectExecuted;
    }
    if (
      result.reject === 'patched' &&
      optionalString(result.target) &&
      typeof result.namespace === 'string' &&
      typeof result.name === 'string' &&
      isRejectionFact(result.rejection)
    ) {
      return result as MigrationRejectExecuted;
    }
  }
  return { reject: 'unreadable' };
}

const PREPARE_CANCELLED =
  'The rejection review was cancelled before it finished; nothing was prepared and nothing was written.';

const RESULT_UNREADABLE =
  'The rejection ran, but its reply did not match the expected receipt shape. Nothing is retried here — Check status inspects the plan as it answers now.';

const RUN_CANCELLED =
  'The rejection run was cancelled before it reported a receipt. Whether the server accepted status.phase = rejected is unknown here; Check status reads the plan without retrying.';

interface ReceiptFactRow {
  readonly fact: string;
  readonly outcome: string;
}

const RECEIPT_COLUMNS: readonly DataColumn<ReceiptFactRow>[] = [
  { id: 'fact', header: 'Fact', cell: (row) => row.fact },
  { id: 'outcome', header: 'What answered', cell: (row) => row.outcome },
];

const NO_SORT: SortState = { column: 'fact', direction: 'ascending' };
const keepSort = (): void => undefined;

interface HeldReview {
  readonly detail: MigrationPlanDetail;
  readonly plan: PlanView;
}

export function MigrationRejectFlow({
  target,
  namespace,
  name,
  viewedDetail,
  onRan,
  onCheckStatus,
  onClose,
  prepare,
}: MigrationRejectFlowProps): ReactNode {
  const scope = useScope();
  const info = usePlatform();
  const startPrepare = prepare ?? opStartMigrationRejectPrepare;
  const prepareRead = useRead<MigrationRejectPrepared>();
  const [review, setReview] = useState<HeldReview | null>(null);
  const [outcome, setOutcome] = useState<RunOutcome | null>(null);
  const [failure, showFailure] = useShownFailure();
  const ranTitle = useRef('');
  // Synchronous settled flag so PlanConfirm's post-confirm onClose leaves receipt/error open (GOTCHA-934).
  const ranRef = useRef<RunOutcome | 'failed' | null>(null);
  const alive = useRef(false);
  const started = useRef(false);

  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  const discardIfReady = useCallback((prepared: MigrationRejectPrepared): void => {
    if (prepared.prepare !== 'ready') return;
    opDiscard(prepared.plan.opId).catch(reportUnlessLocked(`op_discard ${prepared.plan.opId}`));
  }, []);

  const form = useCallback(
    (): MigrationRejectForm => ({
      target,
      namespace,
      name,
    }),
    [target, namespace, name],
  );

  const startReview = useCallback(async (): Promise<void> => {
    const prepared = await prepareRead.run(() => startPrepare(form()), discardIfReady);
    if (prepared === null) return;
    if (!alive.current || scope.gone()) {
      discardIfReady(prepared);
      return;
    }
    if (prepared.prepare === 'ready') {
      if (
        prepared.plan.target !== target ||
        prepared.plan.gesture !== 'os' ||
        prepared.detail.scope.scopeType !== 'platform'
      ) {
        discardIfReady(prepared);
        showFailure(
          plainError(
            `The native rejection review for ${namespace}/${name} did not match target ${target}, platform scope, and OS confirmation. Nothing was submitted.`,
          ),
        );
        return;
      }
      holdPlan(scope, prepared.plan.opId);
      setReview({ detail: prepared.detail, plan: prepared.plan });
      return;
    }
    showFailure(plainError(preparedRejectRefusalLine(prepared)));
  }, [
    prepareRead,
    startPrepare,
    form,
    discardIfReady,
    scope,
    target,
    namespace,
    name,
    showFailure,
  ]);

  useEffect(() => {
    if (started.current) return;
    started.current = true;
    if (scope.gone()) return;
    void startReview();
  }, [scope.gone, startReview]);

  const prepareState = prepareRead.state;
  useEffect(() => {
    if (!alive.current || scope.gone()) return;
    if (prepareState.status === 'failed') showFailure(prepareState.error);
    else if (prepareState.status === 'cancelled') showFailure(plainError(PREPARE_CANCELLED));
  }, [prepareState, scope, showFailure]);

  const applied = (result: JsonValue, ran: PlanView): void => {
    const decoded = outcomeOf(result);
    ranRef.current = decoded;
    setReview(null);
    ranTitle.current = ran.title;
    setOutcome(decoded);
  };

  const runFailed = (error: UiError, change: string): void => {
    ranRef.current = 'failed';
    setReview(null);
    ranTitle.current = change;
    showFailure(
      error.code === CORE_ERROR_CODES.OP_CANCELLED ? plainError(RUN_CANCELLED) : error,
      change,
    );
  };

  const headline = (what: RunOutcome): string => {
    switch (what.reject) {
      case 'patched':
        return rejectionFactWords(what.rejection, {
          target: what.target ?? target,
          namespace: what.namespace,
          name: what.name,
        });
      case 'refused':
        return noRejectionExecutionLine(what.why);
      case 'unreadable':
        return RESULT_UNREADABLE;
    }
  };

  const receiptSub = (what: RunOutcome): string => {
    if (what.reject === 'patched') {
      if (what.rejection.rejection === 'recorded') {
        return 'Rejection recorded — controller handles rollback separately';
      }
      if (what.rejection.rejection === 'unknown') {
        return 'Patch reply lost — single readback shown';
      }
      return 'Patch not accepted';
    }
    if (what.reject === 'refused') return 'Nothing was written';
    return 'Nothing is claimed';
  };

  const closeOutcome = (): void => {
    setOutcome(null);
    onClose();
  };

  const handleCheckStatus = (): void => {
    setOutcome(null);
    showFailure(null);
    onCheckStatus();
    onClose();
  };

  const preparing =
    (prepareState.status === 'idle' || prepareState.status === 'running') &&
    review === null &&
    outcome === null &&
    failure === null;

  return (
    <>
      {preparing && (
        <Modal
          title="Preparing rejection review"
          width={540}
          onClose={onClose}
          footer={<Button onClick={onClose}>Cancel</Button>}
        >
          <p style={{ margin: 0 }} role="note">
            Reading {namespace}/{name} on {target} cleanly from the cluster before asking for
            confirmation — nothing is written while preparing.
          </p>
        </Modal>
      )}
      {review !== null && (
        <PlanConfirm
          view={review.plan}
          title={review.plan.title}
          confirmLabel="Reject plan"
          width={760}
          auth={info.auth}
          {...(onRan !== undefined && { onRan: () => onRan() })}
          body={<HeldReviewBody target={target} viewedDetail={viewedDetail} held={review.detail} />}
          onDone={(result) => applied(result, review.plan)}
          onFailed={runFailed}
          onClose={() => {
            setReview(null);
            if (ranRef.current === null) onClose();
          }}
        />
      )}
      {outcome !== null && (
        <Modal
          title={ranTitle.current === '' ? 'Rejection result' : ranTitle.current}
          sub={receiptSub(outcome)}
          width={720}
          onClose={closeOutcome}
          footer={
            <>
              <Button variant="primary" onClick={handleCheckStatus}>
                Check status
              </Button>
              <Button onClick={closeOutcome}>Close</Button>
            </>
          }
        >
          <div style={{ display: 'grid', gap: 12 }}>
            <p style={{ margin: 0 }} role="note">
              {headline(outcome)}
            </p>
            {outcome.reject === 'patched' && (
              <DataTable<ReceiptFactRow>
                label="Rejection receipt"
                columns={RECEIPT_COLUMNS}
                rows={[
                  { fact: 'Target', outcome: outcome.target ?? target },
                  { fact: 'Plan', outcome: `${outcome.namespace}/${outcome.name}` },
                  {
                    fact: 'Status write',
                    outcome: rejectionFactWords(outcome.rejection, {
                      target: outcome.target ?? target,
                      namespace: outcome.namespace,
                      name: outcome.name,
                    }),
                  },
                ]}
                rowKey={(row) => row.fact}
                sort={NO_SORT}
                onSort={keepSort}
                empty="No receipt recorded."
              />
            )}
          </div>
        </Modal>
      )}
      {failure !== null && (
        <Modal
          title={failure.change ?? 'Reject migration plan'}
          sub={failure.change === null ? 'Nothing was written.' : undefined}
          width={640}
          layer="form"
          onClose={() => {
            showFailure(null);
            onClose();
          }}
          footer={
            <>
              <Button onClick={handleCheckStatus}>Check status</Button>
              <Button
                onClick={() => {
                  showFailure(null);
                  onClose();
                }}
              >
                Back
              </Button>
            </>
          }
        >
          <ErrorPanel error={failure.error} />
        </Modal>
      )}
    </>
  );
}

function HeldReviewBody({
  target,
  viewedDetail,
  held,
}: {
  target: string;
  viewedDetail: MigrationPlanDetail;
  held: MigrationPlanDetail;
}): ReactNode {
  const drifted = detailChanged(viewedDetail, held);
  const rejectEffect =
    held.scope.scopeType === 'platform'
      ? platformRejectEffect(held.previousSpecSnapshot, held.trigger.from, held.trigger.to)
      : null;
  return (
    <div className="approve-review-body">
      {drifted && (
        <AlertCallout tone="warn" title="This plan changed since you opened it">
          <p style={{ margin: 0 }}>
            Review the freshly fetched facts below carefully before confirming. Confirming is bound
            strictly to this snapshot and never auto-executes.
          </p>
        </AlertCallout>
      )}
      <div className="approve-review-meta">
        <div className="approve-review-row">
          <span>
            Target: <code>{target}</code>
          </span>
          <span>
            Plan:{' '}
            <code>
              {held.namespace ?? '?'}/{held.name ?? '?'}
            </code>
          </span>
          <StatusPill tone="warn" dot size={20}>
            {held.phase ?? 'pending-approval'}
          </StatusPill>
          <span>
            Scope: <code>{held.scope.scopeType ?? '?'}</code>
          </span>
          {held.scope.components.length > 0 && (
            <span>
              Components:{' '}
              {held.scope.components.map((component) => (
                <code key={component} style={{ marginRight: 6 }}>
                  {component}
                </code>
              ))}
            </span>
          )}
        </div>
        {rejectEffect !== null && (
          <div className="approve-review-row">
            <span>On reject: {rejectEffect}</span>
          </div>
        )}
        <div className="approve-review-row">
          <span>
            Trigger: <code>{held.trigger.triggerType ?? '?'}</code> on{' '}
            <code>{held.trigger.field ?? '?'}</code> (
            <ValueCell value={held.trigger.from} label="from" /> →{' '}
            <ValueCell value={held.trigger.to} label="to" />)
          </span>
        </div>
        <HashFact hash={held.trigger.approvedSpecHash} scopeType={held.scope.scopeType} />
        <div className="approve-review-row">
          <span>
            Primary risk: <code>{held.risks.classification ?? '— (none recorded)'}</code>
          </span>
          {held.risks.classifications.length > 0 && (
            <span>
              Roll-up:{' '}
              {held.risks.classifications.map((c) => (
                <code key={c} style={{ marginRight: 6 }}>
                  {c}
                </code>
              ))}
            </span>
          )}
          <span>
            Reversible:{' '}
            <code>
              {held.risks.reversible === null
                ? '— (not recorded)'
                : held.risks.reversible
                  ? 'yes'
                  : 'no'}
            </code>
          </span>
          <span>
            Full backup:{' '}
            <code>
              {held.risks.requiresFullBackup === null
                ? '— (not recorded)'
                : held.risks.requiresFullBackup
                  ? 'yes'
                  : 'no'}
            </code>
          </span>
          {held.risks.estimatedDowntime !== null && (
            <span>
              Downtime: <code>{held.risks.estimatedDowntime}</code>
            </span>
          )}
          {held.risks.dataVolume !== null && (
            <span>
              Volume: <code>{held.risks.dataVolume}</code>
            </span>
          )}
        </div>
      </div>
      <ChangesTable changes={held.changes} scopeType={held.scope.scopeType} />
      <div className="approve-review-meta">
        <strong style={{ fontSize: 'var(--fs-sm)' }}>
          Execution steps ({held.planSteps.length})
        </strong>
        {held.planSteps.length === 0 ? (
          <p style={{ margin: 0, color: 'var(--fg-faint)' }}>No execution steps recorded.</p>
        ) : (
          <ol style={{ margin: 0, paddingLeft: 18, display: 'grid', gap: 3 }}>
            {held.planSteps.map((step, index) => (
              <li key={step.step ?? index}>
                {step.action ?? '?'}
                {step.estimatedDuration !== null && ` · ${step.estimatedDuration}`}
                {step.reversible !== null &&
                  (step.reversible ? ' · reversible' : ' · not reversible')}
              </li>
            ))}
          </ol>
        )}
      </div>
      <p style={{ margin: 0, fontSize: 'var(--fs-xs)', color: 'var(--fg-muted)' }}>
        Confirming verifies your OS identity and writes only <code>status.phase = rejected</code>{' '}
        guarded by this snapshot&apos;s cluster identity. The admission webhook or RBAC may still
        refuse external status writes.
      </p>
    </div>
  );
}
