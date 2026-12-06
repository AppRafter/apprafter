// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The actual Restart owner (WI-1111): the detail route's ask (restart/AppRestart's
// AppRestartAsk, WI-1107's explicit one/every choice) becomes the real native prepare —
// `op_start_app_restart_prepare` (WI-1110) with EXACTLY the page's selected target, the
// read's own registration `metadata.name`, and the scope mapped to its wire shape. The
// page's workload pick beside a bundle ask has no field to arrive in: the native review
// derives the workload set from the registration's own refs alone.
//
// A ready answer's BOUNDED review is HELD on this overlay's scope and confirmed ONCE
// through the ordinary PlanConfirm — no destructive gesture, no type-the-name guard: a
// restart replaces pods and loses nothing, so the plan's `gesture` is `none`. The
// confirmation stays short: the target, the registration, and the plan's own rows — one
// Deployment roll row per reviewed workload, asking the restart by its real desired
// replica count, with the record's own row only where the workload's Application CR was
// held (a CR absent at prepare is said on the roll row, and the executor writes no
// record), and a paused migration's notice riding the row it is true of. Cancel, Esc and
// the lock end the overlay or discard the held plan: nothing is executed.
//
// The run's typed result (`RestartApplied`, WI-1105) is decoded HERE and kept in this
// component's state, which lives at the host's overlay level — above the detail page whose
// read the run outran — so it stays visible past PlanConfirm's settled onClose (the Remove
// regression, WI-1100). Receipts are shown per workload exactly as they answer: the roll's
// REQUESTED acceptance is never worded as a finished rollout (the pods are replaced by a
// controller afterwards), the record's fact is held beside the roll's so a requested roll
// whose record failed stays visible as the partial change it is, and a stopped run's
// untouched tail is named. The one way on from an unknown (or from any run that did not
// report) is Check status: it rereads the exact registration and workload on this target —
// read-only, never a retry, never a re-execute, never a second write.
import { type ReactNode, useCallback, useEffect, useRef, useState } from 'react';
import { Button } from '../../../components/Button';
import { type DataColumn, DataTable, type SortState } from '../../../components/DataTable';
import { ErrorPanel } from '../../../components/ErrorPanel';
import { Modal } from '../../../components/Modal';
import { PlanConfirm } from '../../../components/PlanConfirm';
import { opDiscard, opStartAppRestartPrepare } from '../../../ipc/api';
import type { AppRestartForm } from '../../../ipc/generated/AppRestartForm';
import type { AppRestartPrepared } from '../../../ipc/generated/AppRestartPrepared';
import { CORE_ERROR_CODES } from '../../../ipc/generated/core-errors';
import type { OpId } from '../../../ipc/generated/OpId';
import type { PlanView } from '../../../ipc/generated/PlanView';
import type { RestartApplied } from '../../../ipc/generated/RestartApplied';
import type { JsonValue } from '../../../ipc/generated/serde_json/JsonValue';
import type { UiError } from '../../../ipc/generated/UiError';
import { holdPlan } from '../../../ipc/heldPlans';
import { reportUnlessLocked } from '../../../ipc/plans';
import { usePlatform } from '../../../state/platform';
import { useRead } from '../../../state/read';
import { useScope } from '../../../state/scope';
import { useShownFailure } from '../../../state/shownFailure';
import { plainError } from '../add/words';
import type { AppRestartAsk } from './AppRestart';
import {
  noRestartExecutionLine,
  preparedRestartRefusalLine,
  type RestartReceiptRow,
  receiptRow,
  restartTemplateFacts,
} from './words';

export interface AppRestartFlowProps {
  /** The route's explicit target: the only target the prepare names, verbatim. */
  readonly target: string;
  /** The detail page's ask — the read's own registration, and the explicit one/every scope. */
  readonly ask: AppRestartAsk;
  /**
   * The acknowledged way on from a result that is not a full typed answer: the host rereads
   * the exact registration and workload on this target — a new read, never a resend.
   */
  readonly onCheckStatus: () => void;
  readonly onClose: () => void;
  /**
   * The prepare read's one wire method, as `api.opStartAppRestartPrepare` implements it;
   * the host passes the real client, a test its own.
   */
  readonly prepare?: ((form: AppRestartForm) => Promise<OpId>) | undefined;
}

/** A completed run whose result was not the typed `RestartApplied`: nothing is claimed. */
type Outcome = RestartApplied | { readonly restarted: 'unreadable' };

const object = (v: unknown): v is Record<string, unknown> =>
  v !== null && typeof v === 'object' && !Array.isArray(v);
const names = (v: unknown): boolean =>
  Array.isArray(v) && v.every((name: unknown) => typeof name === 'string');

function hasReceipt(v: unknown): boolean {
  if (!object(v) || typeof v.workload !== 'string' || typeof v.namespace !== 'string') return false;
  const fact = (value: unknown, key: string, tags: string[]) =>
    object(value) &&
    typeof value[key] === 'string' &&
    tags.includes(value[key]) &&
    (value[key] !== 'refused' || typeof value.kind === 'string');
  const stopped = ['refused', 'conflict', 'unknown', 'not_attempted'];
  return (
    fact(v.roll, 'roll', ['requested', ...stopped]) &&
    fact(v.record, 'record', ['recorded', 'absent', ...stopped])
  );
}

function hasRefusal(v: unknown): boolean {
  if (!object(v)) return false;
  if (v.refused === 'wrong_target')
    return typeof v.expected === 'string' && typeof v.carried === 'string';
  if (v.refused === 'no_longer_as_reviewed') return typeof v.about === 'string';
  if (v.refused !== 'review_refused' || !object(v.why)) return false;
  const why = v.why;
  switch (why.why) {
    case 'invalid_name':
    case 'duplicate_workload':
      return typeof why.name === 'string';
    case 'missing':
    case 'no_observed_inventory':
    case 'raw_workloads':
      return typeof why.selected === 'string';
    case 'unknown_workload':
      return typeof why.asked === 'string' && names(why.available);
    case 'unplaceable_workload':
      return typeof why.workload === 'string';
    case 'missing_deployment':
      return typeof why.workload === 'string' && typeof why.namespace === 'string';
    case 'unholdable_identity':
      return (
        (why.workload === null || typeof why.workload === 'string') &&
        ['registration', 'deployment', 'application'].some((k) => k === why.object)
      );
    case 'nothing_to_replace': {
      const review = why.review;
      const measured = (w: unknown) =>
        object(w) &&
        typeof w.name === 'string' &&
        (w.pre_restore_replicas === null || typeof w.pre_restore_replicas === 'string');
      return (
        object(review) &&
        review.review === 'refused' &&
        Array.isArray(review.idle) &&
        Array.isArray(review.live) &&
        review.idle.every(measured) &&
        review.live.every(measured)
      );
    }
    default:
      return false;
  }
}

/** An incomplete operation result must not become a success message or a broken receipt table. */
export function outcomeOf(result: JsonValue): Outcome {
  if (object(result)) {
    if (result.restarted === 'refused' && hasRefusal(result.why)) return result as RestartApplied;
    if (
      (result.restarted === 'applied' || result.restarted === 'stopped') &&
      typeof result.at === 'string' &&
      Array.isArray(result.receipts) &&
      result.receipts.every(hasReceipt) &&
      (result.restarted === 'stopped' ? names(result.notAttempted) : result.receipts.length > 0)
    ) {
      return result as RestartApplied;
    }
  }
  return { restarted: 'unreadable' };
}

/** A prepare read the review cancelled: nothing was prepared, nothing will be. */
const PREPARE_CANCELLED =
  'The review was cancelled before it finished; nothing was prepared and nothing was written.';

/** The plan ran, but its result is not the typed restart answer. */
const RESULT_UNREADABLE =
  'The plan ran, but its result was not the restart’s typed answer. Nothing is claimed here — Check status reads the registration as it answers now.';

/** A run that ended without its receipts: what the server accepted is not known from here. */
const RUN_CANCELLED =
  'The restart run was cancelled before it reported its receipts. What the server accepted is not known from here; Check status reads the registration — nothing is retried.';

const RECEIPT_COLUMNS: readonly DataColumn<RestartReceiptRow>[] = [
  { id: 'workload', header: 'Workload', cell: (row) => row.workload },
  { id: 'namespace', header: 'Namespace', cell: (row) => row.namespace },
  { id: 'roll', header: 'Roll', cell: (row) => row.roll },
  { id: 'record', header: 'Record', cell: (row) => row.record },
];

/** No column sorts (the receipts stay in the held order): the sort props are inert. */
const NO_SORT: SortState = { column: 'workload', direction: 'ascending' };
const keepSort = (): void => undefined;

export function AppRestartFlow({
  target,
  ask,
  onCheckStatus,
  onClose,
  prepare,
}: AppRestartFlowProps): ReactNode {
  const scope = useScope();
  const info = usePlatform();
  const startPrepare = prepare ?? opStartAppRestartPrepare;
  const prepareRead = useRead<AppRestartPrepared>();
  const [plan, setPlan] = useState<PlanView | null>(null);
  const [outcome, setOutcome] = useState<Outcome | null>(null);
  const [failure, showFailure] = useShownFailure();
  const ranTitle = useRef('');
  /**
   * A settled run, as the handlers' latest fact — set SYNCHRONOUSLY in `applied` and
   * `runFailed`, before any state update lands. The confirm dialog calls its own `onClose`
   * after a finished run as well (its form's settled close), and that close must leave the
   * outer receipts — or the failure — visible; only a close BEFORE any run is a real
   * cancel: the overlay goes with it, the unstarted plan already discarded by the confirm.
   */
  const ranRef = useRef<Outcome | 'failed' | null>(null);
  const alive = useRef(false);
  const started = useRef(false);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  const discardIfReady = useCallback((prepared: AppRestartPrepared): void => {
    if (prepared.prepare !== 'ready') return;
    opDiscard(prepared.plan.opId).catch(reportUnlessLocked(`op_discard ${prepared.plan.opId}`));
  }, []);

  // The form, as the wire carries it (generated/AppRestartForm): the route's explicit
  // target, the read's own registration name, the scope as its wire shape — and nothing
  // else. No namespace, no workload array, no replica count, no timestamp: the native
  // review derives the set from the registration's own refs.
  const form = useCallback(
    (): AppRestartForm => ({
      target,
      registration: ask.registration,
      scope:
        ask.scope.scope === 'one'
          ? { scope: 'one', workload: ask.scope.workload }
          : { scope: 'every' },
    }),
    [target, ask],
  );

  const startReview = useCallback(async (): Promise<void> => {
    const prepared = await prepareRead.run(() => startPrepare(form()), discardIfReady);
    if (prepared === null) return;
    if (!alive.current || scope.gone()) {
      // The answer arrived to a mount or a scope that no longer stands: the plan, if any,
      // goes with them — after the await is exactly when it would silently leak.
      discardIfReady(prepared);
      return;
    }
    // `ready` is the ONE arm with something to confirm: its bounded plan is held on this
    // overlay's scope, so the overlay's going (closed, tab closed, lock) discards it with
    // the same registration. Every other arm is a typed end with nothing written.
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
      holdPlan(scope, prepared.plan.opId);
      setPlan(prepared.plan);
      return;
    }
    showFailure(plainError(preparedRestartRefusalLine(prepared)));
  }, [prepareRead, startPrepare, form, discardIfReady, scope, showFailure, target]);

  // The ask IS the review request: the prepare starts once, on the mount — the guard is the
  // ref, so a re-run of this effect (any render) is a no-op, and a scope already gone never
  // starts one at all.
  useEffect(() => {
    if (started.current) return;
    started.current = true;
    if (scope.gone()) return;
    void startReview();
  }, [scope.gone, startReview]);

  // The prepare read's ends that are not an answer — a failure or a cancel of the read
  // itself: nothing ran, nothing was prepared (an answer's own refusals show below).
  const prepareState = prepareRead.state;
  useEffect(() => {
    if (!alive.current || scope.gone()) return;
    if (prepareState.status === 'failed') showFailure(prepareState.error);
    else if (prepareState.status === 'cancelled') showFailure(plainError(PREPARE_CANCELLED));
  }, [prepareState, scope, showFailure]);

  /** The confirmed run's end, decoded: the raw result is never shown as success or failure. */
  const applied = (result: JsonValue, ran: PlanView): void => {
    const outcome = outcomeOf(result);
    ranRef.current = outcome;
    setPlan(null);
    ranTitle.current = ran.title;
    setOutcome(outcome);
  };

  const runFailed = (error: UiError, change: string): void => {
    ranRef.current = 'failed';
    setPlan(null);
    ranTitle.current = change;
    // A run that did not report may still have written: the read-only status is the way on,
    // and nothing is retried here — not for an unknown, not for a cancel, not for an error.
    showFailure(
      error.code === CORE_ERROR_CODES.OP_CANCELLED ? plainError(RUN_CANCELLED) : error,
      change,
    );
  };

  const headline = (what: Outcome): ReactNode => {
    switch (what.restarted) {
      case 'applied':
        return 'Every held workload answered definitively. A requested roll is not a finished rollout — a controller replaces the pods afterwards; Check status reads the registration as it answers now.';
      case 'stopped':
        return 'The run stopped at the first workload that did not answer definitively. The attempted workloads are listed below; the rest were never attempted — no retry happens here.';
      case 'refused':
        return noRestartExecutionLine(what.why);
      case 'unreadable':
        return RESULT_UNREADABLE;
      default: {
        const rest: never = what;
        return rest;
      }
    }
  };

  const closeOutcome = (): void => {
    setOutcome(null);
    onClose();
  };

  const preparing =
    (prepareState.status === 'idle' || prepareState.status === 'running') &&
    plan === null &&
    outcome === null &&
    failure === null;
  return (
    <>
      {preparing && (
        <Modal
          title="Preparing the restart review"
          width={520}
          onClose={onClose}
          footer={<Button onClick={onClose}>Cancel</Button>}
        >
          <p style={{ margin: 0 }} role="note">
            The restart of {ask.registration} is being reviewed against {target} — nothing is
            written while it is prepared.
          </p>
        </Modal>
      )}
      {plan !== null && (
        <PlanConfirm
          view={plan}
          title={plan.title}
          confirmLabel="Restart workloads"
          auth={info.auth}
          body={
            <>
              <p style={{ margin: 0 }}>
                The restart runs on target {plan.target}.{' '}
                {ask.scope.scope === 'one'
                  ? `Only workload “${ask.scope.workload}” of registration ${ask.registration} is reviewed.`
                  : `Every workload registration ${ask.registration} deploys is reviewed.`}{' '}
                The reviewed workloads with their namespaces and desired replica counts are listed
                below, exactly as the review holds them.
              </p>
              <p style={{ margin: 0 }}>
                Confirming requests the restart of each Deployment and records it on the workload’s
                Application only where one exists. This is not a finished rollout — the pods are
                replaced by a controller afterwards.
              </p>
              <p style={{ margin: 0 }}>{restartTemplateFacts.join(' ')}</p>
            </>
          }
          onDone={(result) => applied(result, plan)}
          onFailed={runFailed}
          onClose={() => {
            // A close before any run is the real cancel: the confirm has discarded its own
            // unstarted plan, nothing was executed, and this overlay goes with it. After a
            // run this same close is the inner confirm's settled close — the receipts or
            // the failure stay up (ranRef was set synchronously in onDone/onFailed).
            setPlan(null);
            if (ranRef.current === null) onClose();
          }}
        />
      )}
      {outcome !== null && (
        <Modal
          title={ranTitle.current === '' ? 'Restart result' : ranTitle.current}
          sub={outcome.restarted === 'applied' ? undefined : 'Not a finished rollout'}
          width={720}
          onClose={closeOutcome}
          footer={
            <>
              <Button onClick={onCheckStatus}>Check status</Button>
              <Button onClick={closeOutcome}>Close</Button>
            </>
          }
        >
          <div style={{ display: 'grid', gap: 12 }}>
            <p style={{ margin: 0 }} role="note">
              {headline(outcome)}
            </p>
            {outcome.restarted === 'applied' && (
              <DataTable<RestartReceiptRow>
                label="Restart receipts"
                columns={RECEIPT_COLUMNS}
                rows={outcome.receipts.map((receipt) => receiptRow(receipt, receipt.target))}
                rowKey={(row) => `${row.workload}/${row.namespace}`}
                sort={NO_SORT}
                onSort={keepSort}
                empty="The answer named no receipts."
              />
            )}
            {outcome.restarted === 'stopped' && (
              <>
                <DataTable<RestartReceiptRow>
                  label="Restart receipts of the attempted workloads"
                  columns={RECEIPT_COLUMNS}
                  rows={outcome.receipts.map((receipt) => receiptRow(receipt, receipt.target))}
                  rowKey={(row) => `${row.workload}/${row.namespace}`}
                  sort={NO_SORT}
                  onSort={keepSort}
                  empty="The run stopped before any workload was attempted."
                />
                {outcome.notAttempted.length > 0 && (
                  <p style={{ margin: 0, color: 'var(--fg-faint)', fontSize: 12 }} role="note">
                    Never attempted: {outcome.notAttempted.join(', ')}. The run stopped before them
                    — no retry happens here.
                  </p>
                )}
              </>
            )}
          </div>
        </Modal>
      )}
      {failure !== null && (
        <Modal
          title={failure.change ?? 'Restart workloads'}
          sub={failure.change === null ? 'Nothing was submitted.' : undefined}
          width={640}
          layer="form"
          onClose={() => {
            // The failure's dismissal ends this overlay: with the confirm gone there is
            // nothing else mounted, and an empty overlay would only block the page.
            showFailure(null);
            onClose();
          }}
          footer={
            <>
              {/* The read-only way on when a run's end carried no receipts: this overlay —
                  whose facts may be stale — closes, the exact registration and workload on
                  this target are reread, and nothing is re-executed or resent. */}
              <Button onClick={onCheckStatus}>Check status</Button>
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
