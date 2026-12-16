// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The actual Rollback owner (WI-1117): the detail route's ask (rollback/AppRollback's
// AppRollbackAsk, WI-1113's explicit scope + target choices) becomes the real native prepare
// — `op_start_app_rollback_prepare` (WI-1116) with EXACTLY the page's selected target, the
// read's own registration `metadata.name`, the scope mapped to its closed wire shape, and the
// destination as its own closed choice (the INNER tag exactly `to`). Nothing else is sent:
// no namespace, no workload member list, no computed image reference — the native review
// derives them from the cluster's own answers.
//
// A ready answer's BOUNDED review is HELD on this overlay's scope and confirmed ONCE through
// the ordinary PlanConfirm — no destructive gesture, no type-the-name guard: a rollback's
// plan is ONE conditional patch or ONE pin apply, so the plan's `gesture` is `none`. The
// confirmation stays short: the target, the registration, and the plan's own rows, exactly
// as the review holds them (the Git arm's revision change row and every re-rendered
// workload; the pin arm's one annotation row with its stop-following-its-tag fact).
//
// The run's typed result (`RollbackExecuted`, WI-1114) is decoded HERE and kept in this
// component's state, which lives at the host's overlay level — above the detail page whose
// read the run outran — so it stays visible past PlanConfirm's settled onClose (the Remove
// regression, WI-1100). The receipt is the ONE write's own fact, exactly as it answered: a
// REQUESTED patch is a requested change beside Argo CD's later reconcile, never a completed
// sync; a PLACED pin is the annotations' acceptance, never a moved image; a conflicted,
// refused or unknown fact says so; a result that is not the typed answer claims nothing.
// The one way on from an unknown (or from any run that did not report) is Check status: it
// rereads this exact target and registration — and for a pin, the receipt's own workload's
// card, even where the page began unpicked — a new read, never a retry, never a second write.
import { type ReactNode, useCallback, useEffect, useRef, useState } from 'react';
import { Button } from '../../../components/Button';
import { type DataColumn, DataTable, type SortState } from '../../../components/DataTable';
import { ErrorPanel } from '../../../components/ErrorPanel';
import { Modal } from '../../../components/Modal';
import { PlanConfirm } from '../../../components/PlanConfirm';
import { opDiscard, opStartAppRollbackPrepare } from '../../../ipc/api';
import type { AppRollbackForm } from '../../../ipc/generated/AppRollbackForm';
import type { AppRollbackPrepared } from '../../../ipc/generated/AppRollbackPrepared';
import { CORE_ERROR_CODES } from '../../../ipc/generated/core-errors';
import type { OpId } from '../../../ipc/generated/OpId';
import type { PinApplyFact } from '../../../ipc/generated/PinApplyFact';
import type { PlanView } from '../../../ipc/generated/PlanView';
import type { RevisionPatchFact } from '../../../ipc/generated/RevisionPatchFact';
import type { RollbackExecuted } from '../../../ipc/generated/RollbackExecuted';
import type { JsonValue } from '../../../ipc/generated/serde_json/JsonValue';
import type { UiError } from '../../../ipc/generated/UiError';
import { holdPlan } from '../../../ipc/heldPlans';
import { reportUnlessLocked } from '../../../ipc/plans';
import { usePlatform } from '../../../state/platform';
import { useRead } from '../../../state/read';
import { useScope } from '../../../state/scope';
import { useShownFailure } from '../../../state/shownFailure';
import { plainError } from '../add/words';
import type { AppRollbackAsk } from './AppRollback';
import {
  noRollbackExecutionLine,
  pinApplyWords,
  preparedRollbackRefusalLine,
  revisionPatchWords,
} from './words';

export interface AppRollbackFlowProps {
  /** The route's explicit target: the only target the prepare names, verbatim. */
  readonly target: string;
  /** The detail page's ask — the read's own registration, the explicit scope and destination. */
  readonly ask: AppRollbackAsk;
  /**
   * The acknowledged way on from a result that is not a full typed answer: the host rereads
   * this target and registration, selecting the workload the receipt names (a pin's own
   * workload; `null` lets the host keep the page's own pick for a registration ask). A new
   * read — never a resend, never a re-execute.
   */
  readonly onCheckStatus: (workload: string | null) => void;
  readonly onClose: () => void;
  /**
   * The prepare read's one wire method, as `api.opStartAppRollbackPrepare` implements it;
   * the host passes the real client, a test its own.
   */
  readonly prepare?: ((form: AppRollbackForm) => Promise<OpId>) | undefined;
}

/** A completed run whose result was not the typed `RollbackExecuted`: nothing is claimed. */
type Outcome = RollbackExecuted | { readonly rollback: 'unreadable' };

const object = (v: unknown): v is Record<string, unknown> =>
  v !== null && typeof v === 'object' && !Array.isArray(v);
const stringArray = (v: unknown): v is string[] =>
  Array.isArray(v) && v.every((entry: unknown) => typeof entry === 'string');
const optionalString = (v: unknown): boolean => v === null || typeof v === 'string';

/** One write fact (`patch`/`pin`): its tag is a known word, and a refusal carries its kind. */
function hasFact(v: unknown, key: string, tags: readonly string[]): boolean {
  if (!object(v) || typeof v[key] !== 'string' || !tags.includes(v[key])) return false;
  return v[key] !== 'refused' || typeof v.kind === 'string';
}
const PATCH_FACTS = ['requested', 'conflict', 'refused', 'unknown', 'not_attempted'] as const;
const PIN_FACTS = ['pinned', 'conflict', 'refused', 'unknown', 'not_attempted'] as const;

function hasPlanWhy(v: unknown): boolean {
  if (!object(v)) return false;
  switch (v.why) {
    case 'invalid_name':
    case 'duplicate_workload':
      return typeof v.name === 'string';
    case 'missing':
      return typeof v.selected === 'string';
    case 'unplaceable_workload':
    case 'unresolvable_pin_ownership':
    case 'git_owned_pin':
      return typeof v.workload === 'string';
    case 'unknown_workload':
      return typeof v.asked === 'string' && stringArray(v.available);
    case 'ambiguous_workload':
      return stringArray(v.candidates);
    case 'not_synced':
      return typeof v.selected === 'string' && optionalString(v.workload);
    case 'unholdable_identity':
      return ['registration', 'application'].some((k) => k === v.object);
    case 'widened_workload':
      return (
        object(v.cause) &&
        (v.cause.fell_to === 'bare_fall_through' ||
          (v.cause.fell_to === 'explicit_revision' && typeof v.cause.to === 'string')) &&
        typeof v.asked === 'string' &&
        typeof v.revision === 'string' &&
        typeof v.application === 'string' &&
        typeof v.workloads === 'number'
      );
    case 'no_op_revision':
      return (
        typeof v.application === 'string' &&
        typeof v.current === 'string' &&
        typeof v.target === 'string'
      );
    case 'foreign_pin_owner':
      return typeof v.workload === 'string' && typeof v.manager === 'string';
    case 'no_op_pin':
      return typeof v.workload === 'string' && typeof v.current === 'string';
    case 'unusable_revision':
      return optionalString(v.to);
    default:
      return false;
  }
}

function hasRefusal(v: unknown): boolean {
  if (!object(v)) return false;
  if (v.refused === 'wrong_target')
    return typeof v.expected === 'string' && typeof v.carried === 'string';
  if (v.refused === 'no_longer_as_reviewed') return typeof v.about === 'string';
  if (v.refused === 'pin_manager_owns_other_fields') return typeof v.workload === 'string';
  return v.refused === 'review_refused' && hasPlanWhy(v.why);
}

/** An incomplete operation result must not become a success message or a broken receipt. */
export function outcomeOf(result: JsonValue): Outcome {
  if (object(result)) {
    if (result.rollback === 'refused' && hasRefusal(result.why)) return result as RollbackExecuted;
    if (
      result.rollback === 'git_revision' &&
      typeof result.application === 'string' &&
      typeof result.from === 'string' &&
      typeof result.to === 'string' &&
      typeof result.at === 'string' &&
      hasFact(result.patch, 'patch', PATCH_FACTS)
    ) {
      return result as RollbackExecuted;
    }
    if (
      result.rollback === 'image_pin' &&
      typeof result.application === 'string' &&
      typeof result.workload === 'string' &&
      typeof result.namespace === 'string' &&
      typeof result.current === 'string' &&
      typeof result.reference === 'string' &&
      typeof result.at === 'string' &&
      hasFact(result.pin, 'pin', PIN_FACTS)
    ) {
      return result as RollbackExecuted;
    }
  }
  return { rollback: 'unreadable' };
}

/** A prepare read the review cancelled: nothing was prepared, nothing will be. */
const PREPARE_CANCELLED =
  'The review was cancelled before it finished; nothing was prepared and nothing was written.';

/** The plan ran, but its result is not the typed rollback answer. */
const RESULT_UNREADABLE =
  'The plan ran, but its result was not the rollback’s typed answer. Nothing is claimed here — Check status reads the registration as it answers now.';

/** A run that ended without its receipt: what the server accepted is not known from here. */
const RUN_CANCELLED =
  'The rollback run was cancelled before it reported its receipt. What the server accepted is not known from here; Check status reads the registration — nothing is retried.';

/** One receipt fact, as the result table's row: names and classified kinds only, no claims. */
interface ReceiptFactRow {
  readonly fact: string;
  readonly outcome: string;
}

const RECEIPT_COLUMNS: readonly DataColumn<ReceiptFactRow>[] = [
  { id: 'fact', header: 'Fact', cell: (row) => row.fact },
  { id: 'outcome', header: 'What answered', cell: (row) => row.outcome },
];

/** No column sorts (the receipt stays in the held order): the sort props are inert. */
const NO_SORT: SortState = { column: 'fact', direction: 'ascending' };
const keepSort = (): void => undefined;

const gitRows = (
  what: Extract<RollbackExecuted, { rollback: 'git_revision' }>,
): ReceiptFactRow[] => {
  const patch: RevisionPatchFact = what.patch;
  return [
    { fact: 'Registration', outcome: what.application },
    { fact: 'Revision change', outcome: `from ${what.from} → to ${what.to} (requested)` },
    {
      fact: 'Patch',
      outcome: revisionPatchWords(patch, {
        application: what.application,
        namespace: what.namespace,
        target: what.target,
      }),
    },
  ];
};

const pinRows = (what: Extract<RollbackExecuted, { rollback: 'image_pin' }>): ReceiptFactRow[] => {
  const pin: PinApplyFact = what.pin;
  return [
    { fact: 'Registration', outcome: what.application },
    { fact: 'Workload', outcome: `${what.workload} (namespace ${what.namespace})` },
    { fact: 'Pin', outcome: `from ${what.current} → pinned ${what.reference}` },
    {
      fact: 'Apply',
      outcome: pinApplyWords(pin, {
        workload: what.workload,
        namespace: what.namespace,
        target: what.target,
      }),
    },
  ];
};

export function AppRollbackFlow({
  target,
  ask,
  onCheckStatus,
  onClose,
  prepare,
}: AppRollbackFlowProps): ReactNode {
  const scope = useScope();
  const info = usePlatform();
  const startPrepare = prepare ?? opStartAppRollbackPrepare;
  const prepareRead = useRead<AppRollbackPrepared>();
  const [plan, setPlan] = useState<PlanView | null>(null);
  const [outcome, setOutcome] = useState<Outcome | null>(null);
  const [failure, showFailure] = useShownFailure();
  const ranTitle = useRef('');
  /**
   * A settled run, as the handlers' latest fact — set SYNCHRONOUSLY in `applied` and
   * `runFailed`, before any state update lands. The confirm dialog calls its own `onClose`
   * after a finished run as well (its form's settled close), and that close must leave the
   * outer receipt — or the failure — visible; only a close BEFORE any run is a real cancel:
   * the overlay goes with it, the unstarted plan already discarded by the confirm.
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

  const discardIfReady = useCallback((prepared: AppRollbackPrepared): void => {
    if (prepared.prepare !== 'ready') return;
    opDiscard(prepared.plan.opId).catch(reportUnlessLocked(`op_discard ${prepared.plan.opId}`));
  }, []);

  // The form, as the wire carries it (generated/AppRollbackForm): the route's explicit
  // target, the read's own registration name, the closed scope and the closed destination —
  // and nothing else. No namespace, no workload list, no computed image reference: the
  // native review derives every resolved fact from the cluster's own answers.
  const form = useCallback(
    (): AppRollbackForm => ({
      target,
      registration: ask.registration,
      scope:
        ask.scope.scope === 'workload'
          ? { scope: 'workload', workload: ask.scope.workload }
          : { scope: 'registration' },
      destination:
        ask.target.to === 'explicit'
          ? { to: 'explicit', value: ask.target.value }
          : { to: 'previous' },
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
    showFailure(plainError(preparedRollbackRefusalLine(prepared)));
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
    switch (what.rollback) {
      case 'git_revision':
        return what.patch.patch === 'requested'
          ? `The targetRevision change of ${what.application} was accepted as a request (${what.from} → ${what.to}). A requested patch is not a completed sync — Argo CD re-renders in its own reconcile cycle; Check status reads the registration as it answers now.`
          : `The rollback of ${what.application} (${what.from} → ${what.to}) ended without an accepted patch. What answered is the receipt below — Check status reads the registration as it answers now.`;
      case 'image_pin':
        return what.pin.pin === 'pinned'
          ? `The pin of workload ${what.workload} (${what.reference}) was placed. The workload stops following its tag until Unpin, and its image move is the operator's reconcile work afterwards — Check status reads the workload as it answers now.`
          : `The pin of workload ${what.workload} (${what.reference}) ended without an accepted apply. What answered is the receipt below — Check status reads the workload as it answers now.`;
      case 'refused':
        return noRollbackExecutionLine(what.why);
      case 'unreadable':
        return RESULT_UNREADABLE;
      default: {
        const rest: never = what;
        return rest;
      }
    }
  };

  const sub = (what: Outcome): string | undefined => {
    switch (what.rollback) {
      case 'git_revision':
        return what.patch.patch === 'requested' ? undefined : 'Not a completed sync';
      case 'image_pin':
        return what.pin.pin === 'pinned' ? undefined : 'Not a placed pin';
      case 'refused':
        return 'Nothing was written';
      case 'unreadable':
        return 'Nothing is claimed';
      default: {
        const rest: never = what;
        return rest;
      }
    }
  };

  /** The workload Check status selects: a pin receipt names its own workload — even where
   *  the page began unpicked; anything else leaves the page's own pick to the host. */
  const statusPick = (): string | null =>
    outcome !== null && outcome.rollback === 'image_pin' ? outcome.workload : null;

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
          title="Preparing the rollback review"
          width={520}
          onClose={onClose}
          footer={<Button onClick={onClose}>Cancel</Button>}
        >
          <p style={{ margin: 0 }} role="note">
            The rollback of {ask.registration} is being reviewed against {target} — nothing is
            written while it is prepared.
          </p>
        </Modal>
      )}
      {plan !== null && (
        <PlanConfirm
          view={plan}
          title={plan.title}
          confirmLabel="Roll back"
          auth={info.auth}
          body={
            <>
              <p style={{ margin: 0 }}>
                The rollback runs on target {plan.target} against registration {ask.registration}.
                The exact change is listed below, as the review holds it — one conditional write,
                nothing beside it.
              </p>
              <p style={{ margin: 0 }}>
                {ask.scope.scope === 'workload'
                  ? `Only workload “${ask.scope.workload}” is addressed — a pin is one workload's annotations, and it stops following its tag until Unpin.`
                  : 'A Git revision changes the registration’s targetRevision, and every workload the registration deploys re-renders with it. This is a requested change — Argo CD reconciles afterwards; it is not a completed sync.'}
              </p>
            </>
          }
          onDone={(result) => applied(result, plan)}
          onFailed={runFailed}
          onClose={() => {
            // A close before any run is the real cancel: the confirm has discarded its own
            // unstarted plan, nothing was executed, and this overlay goes with it. After a
            // run this same close is the inner confirm's settled close — the receipt or
            // the failure stays up (ranRef was set synchronously in onDone/onFailed).
            setPlan(null);
            if (ranRef.current === null) onClose();
          }}
        />
      )}
      {outcome !== null && (
        <Modal
          title={ranTitle.current === '' ? 'Rollback result' : ranTitle.current}
          sub={sub(outcome)}
          width={720}
          onClose={closeOutcome}
          footer={
            <>
              <Button onClick={() => onCheckStatus(statusPick())}>Check status</Button>
              <Button onClick={closeOutcome}>Close</Button>
            </>
          }
        >
          <div style={{ display: 'grid', gap: 12 }}>
            <p style={{ margin: 0 }} role="note">
              {headline(outcome)}
            </p>
            {(outcome.rollback === 'git_revision' || outcome.rollback === 'image_pin') && (
              <DataTable<ReceiptFactRow>
                label="Rollback receipt"
                columns={RECEIPT_COLUMNS}
                rows={outcome.rollback === 'git_revision' ? gitRows(outcome) : pinRows(outcome)}
                rowKey={(row) => row.fact}
                sort={NO_SORT}
                onSort={keepSort}
                empty="The answer named no receipt."
              />
            )}
          </div>
        </Modal>
      )}
      {failure !== null && (
        <Modal
          title={failure.change ?? 'Roll back'}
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
              {/* The read-only way on when a run's end carried no receipt: this overlay —
                  whose facts may be stale — closes, this exact target and registration are
                  reread, and nothing is re-executed or resent. */}
              <Button onClick={() => onCheckStatus(statusPick())}>Check status</Button>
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
