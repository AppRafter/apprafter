// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Modal + PlanConfirm flow for `app rotate-credentials` (WI-1253 / D.6).
// Lets the user target all credential-bearing claims (default) or filter by one claim
// name, reviews the bounded plan via op_start_app_rotate_credentials_prepare, confirms
// once (no destructive OS gesture), and displays per-claim receipts without claiming
// asynchronous rotation completion.
import { type ReactNode, useCallback, useEffect, useRef, useState } from 'react';
import { Button } from '../../../components/Button';
import { type DataColumn, DataTable, type SortState } from '../../../components/DataTable';
import { ErrorPanel } from '../../../components/ErrorPanel';
import { KeyIcon } from '../../../components/icons';
import { Modal } from '../../../components/Modal';
import { PlanConfirm } from '../../../components/PlanConfirm';
import { TextField } from '../../../components/TextField';
import { opDiscard, opStartAppRotateCredentialsPrepare } from '../../../ipc/api';
import type { AppRotateCredentialsForm } from '../../../ipc/generated/AppRotateCredentialsForm';
import type { AppRotateCredentialsPrepared } from '../../../ipc/generated/AppRotateCredentialsPrepared';
import { CORE_ERROR_CODES } from '../../../ipc/generated/core-errors';
import type { NoRotateCredentialsPlan } from '../../../ipc/generated/NoRotateCredentialsPlan';
import type { OpId } from '../../../ipc/generated/OpId';
import type { PlanView } from '../../../ipc/generated/PlanView';
import type { RotateClaimOutcome } from '../../../ipc/generated/RotateClaimOutcome';
import type { RotateClaimReceipt } from '../../../ipc/generated/RotateClaimReceipt';
import type { RotateCredentialsExecuted } from '../../../ipc/generated/RotateCredentialsExecuted';
import type { JsonValue } from '../../../ipc/generated/serde_json/JsonValue';
import type { UiError } from '../../../ipc/generated/UiError';
import { holdPlan } from '../../../ipc/heldPlans';
import { reportUnlessLocked } from '../../../ipc/plans';
import { usePlatform } from '../../../state/platform';
import { useRead } from '../../../state/read';
import { useScope } from '../../../state/scope';
import { useShownFailure } from '../../../state/shownFailure';
import { plainError } from '../add/words';
import type { AppRotateCredentialsAsk } from './AppRotateCredentials';

export interface AppRotateCredentialsFlowProps {
  readonly target: string;
  readonly ask: AppRotateCredentialsAsk;
  readonly onCheckStatus: () => void;
  readonly onClose: () => void;
  readonly prepare?: ((form: AppRotateCredentialsForm) => Promise<OpId>) | undefined;
}

type Outcome = RotateCredentialsExecuted | { readonly rotated: 'unreadable' };

const isObject = (v: unknown): v is Record<string, unknown> =>
  v !== null && typeof v === 'object' && !Array.isArray(v);

const hasReceipt = (v: unknown): v is RotateClaimReceipt =>
  isObject(v) &&
  typeof v.name === 'string' &&
  typeof v.namespace === 'string' &&
  typeof v.claimType === 'string' &&
  isObject(v.outcome) &&
  typeof v.outcome.status === 'string' &&
  ['triggered', 'refused', 'unknown', 'not_attempted'].includes(v.outcome.status);

export function rotateOutcomeOf(result: JsonValue): Outcome {
  if (isObject(result)) {
    if (result.rotated === 'refused' && typeof result.detail === 'string') {
      return result as RotateCredentialsExecuted;
    }
    if (
      (result.rotated === 'triggered' || result.rotated === 'stopped') &&
      typeof result.registration === 'string' &&
      typeof result.requestedAt === 'string' &&
      Array.isArray(result.receipts) &&
      result.receipts.every(hasReceipt) &&
      (result.rotated === 'stopped'
        ? Array.isArray(result.notAttempted) &&
          result.notAttempted.every((s) => typeof s === 'string')
        : true)
    ) {
      return result as RotateCredentialsExecuted;
    }
  }
  return { rotated: 'unreadable' };
}

export function rotateRefusalMessage(why: NoRotateCredentialsPlan): string {
  switch (why.why) {
    case 'invalid_name':
      return `Invalid registration name: “${why.name}”.`;
    case 'missing':
      return `Registration “${why.selected}” was not found on this target.`;
    case 'no_observed_inventory':
      return `Registration “${why.selected}” has no observed AppRafter workloads yet.`;
    case 'no_credential_claims':
      return `Registration “${why.selected}” has no credential-bearing claims (pg, redis, jetstream) to rotate.`;
    case 'no_matching_claim':
      return why.available.length > 0
        ? `No credential-bearing claim matched “${why.filter}”. Available: ${why.available.join(', ')}.`
        : `No credential-bearing claim matched “${why.filter}”.`;
  }
}

function outcomeLabel(outcome: RotateClaimOutcome): string {
  switch (outcome.status) {
    case 'triggered':
      return 'Triggered';
    case 'refused':
      return `Refused (${outcome.kind})`;
    case 'unknown':
      return 'Unknown';
    case 'not_attempted':
      return 'Not attempted';
  }
}

const NO_SORT: SortState = { column: 'claim', direction: 'ascending' };
const keepSort = (): void => undefined;

const RECEIPT_COLUMNS: readonly DataColumn<RotateClaimReceipt>[] = [
  { id: 'claim', header: 'Claim', cell: (row) => row.name },
  { id: 'namespace', header: 'Namespace', cell: (row) => row.namespace },
  { id: 'type', header: 'Type', cell: (row) => row.claimType },
  { id: 'status', header: 'Status', cell: (row) => outcomeLabel(row.outcome) },
];

export function AppRotateCredentialsFlow({
  target,
  ask,
  onCheckStatus,
  onClose,
  prepare = opStartAppRotateCredentialsPrepare,
}: AppRotateCredentialsFlowProps): ReactNode {
  const info = usePlatform();
  const scope = useScope();
  const prepareRead = useRead<AppRotateCredentialsPrepared>();
  const [claimFilter, setClaimFilter] = useState('');
  const [submitted, setSubmitted] = useState(false);
  const [plan, setPlan] = useState<PlanView | null>(null);
  const [refusal, setRefusal] = useState<string | null>(null);
  const [outcome, setOutcome] = useState<Outcome | null>(null);
  const [failure, showFailure] = useShownFailure();
  const ranRef = useRef(false);
  const planTitleRef = useRef('');
  const alive = useRef(false);

  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  const discardIfReady = useCallback((prepared: AppRotateCredentialsPrepared): void => {
    if (prepared.prepare !== 'ready') return;
    opDiscard(prepared.plan.opId).catch(reportUnlessLocked(`op_discard ${prepared.plan.opId}`));
  }, []);

  const startReview = useCallback(async (): Promise<void> => {
    const trimmed = claimFilter.trim();
    const form: AppRotateCredentialsForm = {
      target,
      registration: ask.registration,
      claim: trimmed === '' ? null : trimmed,
    };
    const prepared = await prepareRead.run(() => prepare(form), discardIfReady);
    if (prepared === null) return;
    if (!alive.current || scope.gone()) {
      discardIfReady(prepared);
      return;
    }
    if (prepared.prepare === 'refused') {
      setRefusal(rotateRefusalMessage(prepared.why));
      return;
    }
    if (prepared.prepare === 'ready') {
      if (prepared.plan.target !== target) {
        discardIfReady(prepared);
        showFailure(
          plainError(
            `The review does not name the selected target ${target}. Nothing was submitted.`,
          ),
        );
        return;
      }
      planTitleRef.current = prepared.plan.title;
      holdPlan(scope, prepared.plan.opId);
      setPlan(prepared.plan);
      return;
    }
    showFailure(plainError('The rotation review returned an unknown answer.'));
  }, [
    ask.registration,
    claimFilter,
    discardIfReady,
    prepare,
    prepareRead,
    scope,
    showFailure,
    target,
  ]);

  const prepareState = prepareRead.state;
  useEffect(() => {
    if (!alive.current || scope.gone()) return;
    if (prepareState.status === 'failed') {
      if (prepareState.error.code === CORE_ERROR_CODES.OP_CANCELLED) {
        onClose();
        return;
      }
      showFailure(prepareState.error);
    } else if (prepareState.status === 'cancelled') {
      onClose();
    }
  }, [onClose, prepareState, scope, showFailure]);

  const handleReview = useCallback(() => {
    setRefusal(null);
    setSubmitted(true);
    void startReview();
  }, [startReview]);

  const handleApplied = useCallback((result: JsonValue) => {
    ranRef.current = true;
    setPlan(null);
    setOutcome(rotateOutcomeOf(result));
  }, []);

  const handleRunFailed = useCallback(
    (error: UiError, change: string) => {
      ranRef.current = true;
      setPlan(null);
      const title = change || planTitleRef.current || 'Rotate credentials';
      showFailure(error, title);
    },
    [showFailure],
  );

  const choosing =
    !submitted && plan === null && refusal === null && outcome === null && failure === null;
  const preparing =
    submitted &&
    (prepareState.status === 'idle' || prepareState.status === 'running') &&
    plan === null &&
    refusal === null &&
    outcome === null &&
    failure === null;

  return (
    <>
      {choosing && (
        <Modal
          title={`Rotate credentials · ${ask.registration}`}
          sub="Trigger zero-downtime rotation for credential-bearing claims (pg, redis, jetstream)."
          icon={KeyIcon}
          width={540}
          onClose={onClose}
          footer={
            <>
              <Button onClick={onClose}>Cancel</Button>
              <Button variant="primary" onClick={handleReview}>
                Review rotation
              </Button>
            </>
          }
        >
          <div style={{ display: 'grid', gap: 12 }}>
            <p style={{ margin: 0 }}>
              Target: <strong>{target}</strong>. Leave the filter blank to rotate every
              credential-bearing claim owned by this registration, or enter a claim name, type
              suffix (such as <code>pg</code>), or <code>type/name</code>.
            </p>
            <TextField
              label="Claim filter (optional)"
              value={claimFilter}
              placeholder="All credential-bearing claims"
              onChange={setClaimFilter}
            />
            {ask.knownClaims.length > 0 && (
              <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap' }}>
                {ask.knownClaims.map((name) => (
                  <Button
                    key={name}
                    size={26}
                    variant={claimFilter.trim() === name ? 'primary' : 'ghost'}
                    onClick={() => setClaimFilter(claimFilter.trim() === name ? '' : name)}
                  >
                    {name}
                  </Button>
                ))}
              </div>
            )}
          </div>
        </Modal>
      )}

      {preparing && (
        <Modal
          title="Preparing credential rotation review"
          width={520}
          onClose={onClose}
          footer={<Button onClick={onClose}>Cancel</Button>}
        >
          <p style={{ margin: 0 }} role="note">
            Checking credential-bearing claims for {ask.registration} on {target} — nothing is
            written yet.
          </p>
        </Modal>
      )}

      {refusal !== null && (
        <Modal
          title={`Cannot rotate credentials · ${ask.registration}`}
          width={540}
          onClose={onClose}
          footer={
            <>
              <Button
                onClick={() => {
                  setRefusal(null);
                  setSubmitted(false);
                }}
              >
                Back
              </Button>
              <Button onClick={onClose}>Close</Button>
            </>
          }
        >
          <p style={{ margin: 0 }} role="alert">
            {refusal}
          </p>
        </Modal>
      )}

      {plan !== null && (
        <PlanConfirm
          view={plan}
          title={plan.title}
          confirmLabel="Rotate credentials"
          auth={info.auth}
          body={
            <p style={{ margin: 0 }}>
              Confirming patches <code>apprafter.io/rotate-credentials</code> on each listed{' '}
              <code>ResourceClaim</code> on target <strong>{target}</strong>. The operator then
              performs zero-downtime rotation asynchronously in the cluster.
            </p>
          }
          onDone={handleApplied}
          onFailed={handleRunFailed}
          onClose={() => {
            setPlan(null);
            if (!ranRef.current) onClose();
          }}
        />
      )}

      {outcome !== null && (
        <Modal
          title={planTitleRef.current || 'Credential rotation result'}
          sub="Rotation runs asynchronously in the cluster"
          width={680}
          onClose={onClose}
          footer={
            <>
              <Button onClick={onCheckStatus}>Check status</Button>
              <Button onClick={onClose}>Close</Button>
            </>
          }
        >
          <div style={{ display: 'grid', gap: 12 }}>
            {outcome.rotated === 'triggered' && (
              <>
                <p style={{ margin: 0 }} role="note">
                  Triggered credential rotation for {outcome.receipts.length} claim(s). Check status
                  after the operator finishes rolling credentials and dependent pods.
                </p>
                <DataTable<RotateClaimReceipt>
                  label="Rotation receipts"
                  columns={RECEIPT_COLUMNS}
                  rows={outcome.receipts}
                  rowKey={(row) => `${row.namespace}/${row.name}`}
                  sort={NO_SORT}
                  onSort={keepSort}
                  empty="No claims were updated."
                />
              </>
            )}
            {outcome.rotated === 'stopped' && (
              <>
                <p style={{ margin: 0 }} role="alert">
                  Rotation stopped on the first refused or unknown patch. Remaining claims were not
                  attempted.
                </p>
                <DataTable<RotateClaimReceipt>
                  label="Attempted rotation receipts"
                  columns={RECEIPT_COLUMNS}
                  rows={outcome.receipts}
                  rowKey={(row) => `${row.namespace}/${row.name}`}
                  sort={NO_SORT}
                  onSort={keepSort}
                  empty="No claims were attempted."
                />
                {outcome.notAttempted.length > 0 && (
                  <p style={{ margin: 0, color: 'var(--fg-faint)', fontSize: 12 }} role="note">
                    Not attempted: {outcome.notAttempted.join(', ')}.
                  </p>
                )}
              </>
            )}
            {outcome.rotated === 'refused' && (
              <p style={{ margin: 0 }} role="alert">
                Rotation was refused before any claim was patched: {outcome.detail}
              </p>
            )}
            {outcome.rotated === 'unreadable' && (
              <p style={{ margin: 0 }} role="alert">
                The plan ran, but its result could not be decoded. Check status to verify the
                cluster state.
              </p>
            )}
          </div>
        </Modal>
      )}

      {failure !== null && (
        <Modal
          title={failure.change ?? 'Rotate credentials'}
          width={600}
          layer="form"
          onClose={() => {
            showFailure(null);
            onClose();
          }}
          footer={
            <>
              <Button onClick={onCheckStatus}>Check status</Button>
              <Button
                onClick={() => {
                  showFailure(null);
                  onClose();
                }}
              >
                Close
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
