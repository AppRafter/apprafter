// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The actual Remove owner (WI-1100): the detail route's ask (remove/AppRemove's AppRemoveAsk,
// WI-1098's choices) becomes the real native prepare — `op_start_app_remove_prepare` (WI-1099)
// with EXACTLY the route's explicit target, the selected registration's own `metadata.name`,
// the scope mapped to its wire string, and the retention choice. The ask's group label and the
// page's workload pick are never sent: the form has no field for them, and the group's
// membership is the native review's derivation from the row's actual label alone.
//
// A ready answer's DESTRUCTIVE review is HELD on this overlay's scope and confirmed ONCE
// through the generic PlanConfirm — the ordinary destructive gesture, the type-the-name guard
// (the selected registration), the plan's own changes, and the target named in the dialog.
// Cancel, Esc and the lock end the overlay or discard the held plan: nothing is executed.
//
// The run's typed result (`RemoveApplied`, WI-1097) is decoded HERE and kept in this
// component's state, which lives at the host's overlay level — above the row whose
// disappearance it reports — so it stays visible past PlanConfirm.onClose, past the detail
// page's refresh, and past the reviewed registration reading back as missing. Receipts are
// shown per registration exactly as they answer: requested vs already gone vs conflict vs
// refused vs no-verdict, the keep-data patch's own receipt beside the delete's, and a stopped
// run's untouched tail named. The one way on from an unknown (or from any run that did not
// report) is Check applications: it returns to the selected target's list and triggers that
// list's own real read — never a retry, never a re-execute, never a second write.
import { type ReactNode, useCallback, useEffect, useRef, useState } from 'react';
import { Button } from '../../../components/Button';
import { type DataColumn, DataTable, type SortState } from '../../../components/DataTable';
import { ErrorPanel } from '../../../components/ErrorPanel';
import { Modal } from '../../../components/Modal';
import { PlanConfirm } from '../../../components/PlanConfirm';
import { opDiscard, opStartAppRemovePrepare } from '../../../ipc/api';
import type { AppRemoveForm } from '../../../ipc/generated/AppRemoveForm';
import type { AppRemovePrepared } from '../../../ipc/generated/AppRemovePrepared';
import { CORE_ERROR_CODES } from '../../../ipc/generated/core-errors';
import type { OpId } from '../../../ipc/generated/OpId';
import type { PlanView } from '../../../ipc/generated/PlanView';
import type { RemoveApplied } from '../../../ipc/generated/RemoveApplied';
import type { JsonValue } from '../../../ipc/generated/serde_json/JsonValue';
import type { UiError } from '../../../ipc/generated/UiError';
import { holdPlan } from '../../../ipc/heldPlans';
import { reportUnlessLocked } from '../../../ipc/plans';
import { usePlatform } from '../../../state/platform';
import { useRead } from '../../../state/read';
import { useScope } from '../../../state/scope';
import { useShownFailure } from '../../../state/shownFailure';
import { plainError } from '../add/words';
import type { AppRemoveAsk } from './AppRemove';
import {
  noRemoveExecutionLine,
  preparedRemoveRefusalLine,
  type ReceiptRow,
  receiptRow,
} from './words';

export interface AppRemoveFlowProps {
  /** The route's explicit target: the only target the prepare names, verbatim. */
  readonly target: string;
  /** The detail page's ask — the selected registration, the chosen scope, the retention. */
  readonly ask: AppRemoveAsk;
  /**
   * The acknowledged way on from a result that is not a full typed answer: the host closes
   * this overlay, returns to the selected target's list, and lets that list's own query read
   * again. Read-only — nothing is re-executed, retried or resent here.
   */
  readonly onCheckApplications: () => void;
  readonly onClose: () => void;
  /**
   * The prepare read's one wire method, as `api.opStartAppRemovePrepare` implements it;
   * the host passes the real client, a test its own.
   */
  readonly prepare?: ((form: AppRemoveForm) => Promise<OpId>) | undefined;
}

/** A completed run whose result was not the typed `RemoveApplied`: nothing is claimed. */
type Outcome = RemoveApplied | { readonly removed: 'unreadable' };

/** The raw result decoded: only a shaped `RemoveApplied` passes; anything else is unreadable. */
export function outcomeOf(result: JsonValue): Outcome {
  const candidate = (result ?? null) as Partial<RemoveApplied> | null;
  if (
    typeof candidate === 'object' &&
    candidate !== null &&
    (candidate.removed === 'applied' ||
      candidate.removed === 'stopped' ||
      candidate.removed === 'refused')
  ) {
    return candidate as RemoveApplied;
  }
  return { removed: 'unreadable' };
}

/** A prepare read the review cancelled: nothing was prepared, nothing will be. */
const PREPARE_CANCELLED =
  'The review was cancelled before it finished; nothing was prepared and nothing was written.';

/** The plan ran, but its result is not the typed removal answer. */
const RESULT_UNREADABLE =
  'The plan ran, but its result was not the removal’s typed answer. Nothing is claimed here — Check Applications reads the list as it answers now.';

/** A run that ended without its receipts: what the server accepted is not known from here. */
const RUN_CANCELLED =
  'The removal run was cancelled before it reported its receipts. What the server accepted is not known from here; Check Applications reads the list — nothing is retried.';

const RECEIPT_COLUMNS: readonly DataColumn<ReceiptRow>[] = [
  { id: 'registration', header: 'Registration', cell: (row) => row.registration },
  { id: 'finalizers', header: 'Finalizer change', cell: (row) => row.finalizers },
  { id: 'deletion', header: 'Deletion', cell: (row) => row.deletion },
];

/** No column sorts (the receipts stay in the held order): the sort props are inert. */
const NO_SORT: SortState = { column: 'registration', direction: 'ascending' };
const keepSort = (): void => undefined;

export function AppRemoveFlow({
  target,
  ask,
  onCheckApplications,
  onClose,
  prepare,
}: AppRemoveFlowProps): ReactNode {
  const scope = useScope();
  const info = usePlatform();
  const startPrepare = prepare ?? opStartAppRemovePrepare;
  const prepareRead = useRead<AppRemovePrepared>();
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

  const discardIfReady = useCallback((prepared: AppRemovePrepared): void => {
    if (prepared.prepare !== 'ready') return;
    opDiscard(prepared.plan.opId).catch(reportUnlessLocked(`op_discard ${prepared.plan.opId}`));
  }, []);

  // The form, as the wire carries it (generated/AppRemoveForm): the route's explicit target,
  // the selected row's exact name, the scope as its string, the retention — and nothing else.
  // The group label inside the ask's scope arm and the page's workload pick have no field to
  // arrive in: the native review derives the group from the row's own label.
  const form = useCallback(
    (): AppRemoveForm => ({
      target,
      registration: ask.registration,
      scope: ask.scope.scope === 'logical_group' ? 'logical_group' : 'this_registration',
      keepData: ask.keepData,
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
    // `ready` is the ONE arm with something to confirm: its destructive plan is held on this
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
    showFailure(plainError(preparedRemoveRefusalLine(prepared)));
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
    // A run that did not report may still have written: the read-only list is the way on,
    // and nothing is retried here — not for an unknown, not for a cancel, not for an error.
    showFailure(
      error.code === CORE_ERROR_CODES.OP_CANCELLED ? plainError(RUN_CANCELLED) : error,
      change,
    );
  };

  const headline = (what: Outcome): ReactNode => {
    switch (what.removed) {
      case 'applied':
        return 'Every reviewed registration answered definitively. An accepted request is not a confirmed disappearance, and no line here claims the synced resources or their data are gone.';
      case 'stopped':
        return 'The run stopped before every reviewed registration answered. The attempted members are listed below; the rest were never attempted — no retry happens here.';
      case 'refused':
        return noRemoveExecutionLine(what.why);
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
          title="Preparing the removal review"
          width={520}
          onClose={onClose}
          footer={<Button onClick={onClose}>Cancel</Button>}
        >
          <p style={{ margin: 0 }} role="note">
            The removal of {ask.registration} is being reviewed against {target} — nothing is
            written while it is prepared.
          </p>
        </Modal>
      )}
      {plan !== null && (
        <PlanConfirm
          view={plan}
          title={plan.title}
          confirmLabel="Remove application"
          requireText={ask.registration}
          auth={info.auth}
          body={
            <>
              <p style={{ margin: 0 }}>
                The removal runs on target {plan.target}. The reviewed registrations and the data at
                their risk are listed below, exactly as the review holds them.
              </p>
              <p style={{ margin: 0 }}>
                {ask.keepData
                  ? 'Keep-data: the synced resources and their data are retained; the registrations’ finalizers are cleared first.'
                  : 'Cascading cleanup: the registrations are deleted with their finalizers in place, and Argo CD is asked to clean up the resources it synced.'}
              </p>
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
          title={ranTitle.current === '' ? 'Removal result' : ranTitle.current}
          sub={outcome.removed === 'applied' ? undefined : 'Not a completed removal'}
          width={720}
          onClose={closeOutcome}
          footer={
            <>
              <Button onClick={onCheckApplications}>Check applications</Button>
              <Button onClick={closeOutcome}>Close</Button>
            </>
          }
        >
          <div style={{ display: 'grid', gap: 12 }}>
            <p style={{ margin: 0 }} role="note">
              {headline(outcome)}
            </p>
            {outcome.removed === 'applied' && (
              <DataTable<ReceiptRow>
                label="Removal receipts"
                columns={RECEIPT_COLUMNS}
                rows={outcome.receipts.map((receipt) => receiptRow(receipt, receipt.target))}
                rowKey={(row) => row.registration}
                sort={NO_SORT}
                onSort={keepSort}
                empty="The answer named no receipts."
              />
            )}
            {outcome.removed === 'stopped' && (
              <>
                <DataTable<ReceiptRow>
                  label="Removal receipts of the attempted registrations"
                  columns={RECEIPT_COLUMNS}
                  rows={outcome.receipts.map((receipt) => receiptRow(receipt, receipt.target))}
                  rowKey={(row) => row.registration}
                  sort={NO_SORT}
                  onSort={keepSort}
                  empty="The run stopped before any registration was attempted."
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
          title={failure.change ?? 'Remove application'}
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
                  whose facts may be stale — closes, the selected target's list reads again,
                  and nothing is re-executed or resent. */}
              <Button onClick={onCheckApplications}>Check applications</Button>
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
