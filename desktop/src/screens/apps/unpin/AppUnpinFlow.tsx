// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The actual Unpin owner (WI-1125): the detail route's ask (unpin/AppUnpin's AppUnpinAsk —
// the read's own registration and the exact one workload) becomes the real native prepare —
// `op_start_app_unpin_prepare` (WI-1123) with EXACTLY the page's selected target, the
// registration and the workload. Nothing else is sent: no namespace, no annotation, no old
// pin value, no manager — the native review derives them from the cluster's own answers.
//
// A ready answer's BOUNDED review is HELD on this overlay's scope and confirmed ONCE through
// the ordinary PlanConfirm — no destructive gesture, no type-the-name guard: a release's plan
// is ONE identity-guarded sparse apply, so the plan's `gesture` is `none`. AlreadyUnpinned
// and Refused never present a runnable plan: the measured no-op is its own shown end, and a
// refusal is worded and shown with nothing held.
//
// The run's typed result (`UnpinExecuted`, WI-1121) is decoded HERE and kept in this
// component's state, which lives at the host's overlay level — above the detail page whose
// read the run outran — so it stays visible past PlanConfirm's settled onClose (the Remove
// regression, WI-1100). The receipt is the ONE write's own fact, exactly as it answered: a
// REQUESTED release is the apiserver's acceptance, never a claim that the annotation
// disappeared or the images rolled forward; a definite or unknown receipt says so; a result
// that is not the typed answer claims nothing. The one way on from anything that did not
// fully report is Check status: it rereads this exact target, registration and workload — a
// new read, never a retry, never a second write.
import { type ReactNode, useCallback, useEffect, useRef, useState } from 'react';
import { Button } from '../../../components/Button';
import { type DataColumn, DataTable, type SortState } from '../../../components/DataTable';
import { ErrorPanel } from '../../../components/ErrorPanel';
import { Modal } from '../../../components/Modal';
import { PlanConfirm } from '../../../components/PlanConfirm';
import { opDiscard, opStartAppUnpinPrepare } from '../../../ipc/api';
import type { AppUnpinForm } from '../../../ipc/generated/AppUnpinForm';
import type { AppUnpinPrepared } from '../../../ipc/generated/AppUnpinPrepared';
import { CORE_ERROR_CODES } from '../../../ipc/generated/core-errors';
import type { OpId } from '../../../ipc/generated/OpId';
import type { PlanView } from '../../../ipc/generated/PlanView';
import type { JsonValue } from '../../../ipc/generated/serde_json/JsonValue';
import type { UiError } from '../../../ipc/generated/UiError';
import type { UnpinExecuted } from '../../../ipc/generated/UnpinExecuted';
import { holdPlan } from '../../../ipc/heldPlans';
import { reportUnlessLocked } from '../../../ipc/plans';
import { usePlatform } from '../../../state/platform';
import { useRead } from '../../../state/read';
import { useScope } from '../../../state/scope';
import { useShownFailure } from '../../../state/shownFailure';
import { plainError } from '../add/words';
import type { AppUnpinAsk } from './AppUnpin';
import { noUnpinExecutionLine, preparedUnpinRefusalLine, releaseWords } from './words';

export interface AppUnpinFlowProps {
  /** The route's explicit target: the only target the prepare names, verbatim. */
  readonly target: string;
  /** The detail page's ask — the read's own registration and the exact one workload. */
  readonly ask: AppUnpinAsk;
  /**
   * The acknowledged way on from anything that did not fully report: the host rereads this
   * exact target, registration and workload — the ask's own child, never another. A new
   * read — never a resend, never a re-execute.
   */
  readonly onCheckStatus: () => void;
  readonly onClose: () => void;
  /**
   * The prepare read's one wire method, as `api.opStartAppUnpinPrepare` implements it;
   * the host passes the real client, a test its own.
   */
  readonly prepare?: ((form: AppUnpinForm) => Promise<OpId>) | undefined;
}

/** A completed run whose result was not the typed `UnpinExecuted`: nothing is claimed. */
type RunOutcome = UnpinExecuted | { readonly unpin: 'unreadable' };

/** The shown end: a run's outcome, or the prepare's own measured no-op (no plan existed). */
type Outcome =
  | RunOutcome
  | { readonly unpin: 'not_pinned'; readonly workload: string; readonly namespace: string };

const object = (v: unknown): v is Record<string, unknown> =>
  v !== null && typeof v === 'object' && !Array.isArray(v);
const stringArray = (v: unknown): v is string[] =>
  Array.isArray(v) && v.every((entry: unknown) => typeof entry === 'string');
const optionalString = (v: unknown): boolean => v === null || typeof v === 'string';

/** The release fact (`UnpinReleaseFact`): a known tag word, and a refusal carries its kind. */
function hasReleaseFact(v: unknown): boolean {
  if (!object(v) || typeof v.release !== 'string') return false;
  if (!RELEASE_FACTS.some((tag) => tag === v.release)) return false;
  return v.release !== 'refused' || typeof v.kind === 'string';
}
const RELEASE_FACTS = ['requested', 'conflict', 'refused', 'unknown', 'not_attempted'] as const;

function hasPlanWhy(v: unknown): boolean {
  if (!object(v) || typeof v.why !== 'string') return false;
  switch (v.why) {
    case 'invalid_name':
      return typeof v.name === 'string';
    case 'missing':
      return typeof v.selected === 'string';
    case 'unknown_workload':
      return typeof v.asked === 'string' && stringArray(v.available);
    case 'duplicate_workload':
      return typeof v.name === 'string';
    case 'ambiguous_workload':
      return stringArray(v.candidates);
    case 'unplaceable_workload':
    case 'unreadable_pin':
    case 'unresolvable_pin_ownership':
    case 'git_owned_pin':
    case 'unowned_pin':
    case 'unproven_apply_ownership':
    case 'unrelinquishable_pin':
    case 'unusable_pin':
    case 'extra_pin_manager_fields':
      return typeof v.workload === 'string';
    case 'not_synced':
      return typeof v.selected === 'string' && optionalString(v.workload);
    case 'unholdable_identity':
      return ['registration', 'application'].some((k) => k === v.object);
    case 'foreign_pin_owner':
      return typeof v.workload === 'string' && typeof v.manager === 'string';
    case 'co_owned_pin':
      return typeof v.workload === 'string' && stringArray(v.managers);
    default:
      return false;
  }
}

function hasRefusal(v: unknown): boolean {
  if (!object(v)) return false;
  if (v.refused === 'wrong_target')
    return typeof v.expected === 'string' && typeof v.carried === 'string';
  if (v.refused === 'review_refused') return hasPlanWhy(v.why);
  return v.refused === 'no_longer_as_reviewed' && typeof v.about === 'string';
}

/** An incomplete operation result must not become a success message or a broken receipt. */
export function outcomeOf(result: JsonValue): RunOutcome {
  if (object(result)) {
    if (result.unpin === 'refused' && hasRefusal(result.why)) return result as UnpinExecuted;
    if (
      result.unpin === 'released' &&
      typeof result.application === 'string' &&
      typeof result.workload === 'string' &&
      typeof result.namespace === 'string' &&
      hasReleaseFact(result.release)
    ) {
      return result as UnpinExecuted;
    }
    if (
      result.unpin === 'already_unpinned' &&
      typeof result.application === 'string' &&
      typeof result.workload === 'string' &&
      typeof result.namespace === 'string'
    ) {
      return result as UnpinExecuted;
    }
  }
  return { unpin: 'unreadable' };
}

/** A prepare read the review cancelled: nothing was prepared, nothing will be. */
const PREPARE_CANCELLED =
  'The review was cancelled before it finished; nothing was prepared and nothing was written.';

/** The plan ran, but its result is not the typed unpin answer. */
const RESULT_UNREADABLE =
  'The plan ran, but its result was not the unpin’s typed answer. Nothing is claimed here — Check status reads the workload as it answers now.';

/** A run that ended without its receipt: what the server accepted is not known from here. */
const RUN_CANCELLED =
  'The unpin run was cancelled before it reported its receipt. What the server accepted is not known from here; Check status reads the workload — nothing is retried.';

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

const releaseRows = (what: Extract<UnpinExecuted, { unpin: 'released' }>): ReceiptFactRow[] => [
  { fact: 'Registration', outcome: what.application },
  { fact: 'Workload', outcome: `${what.workload} (namespace ${what.namespace})` },
  {
    fact: 'Release',
    outcome: releaseWords(what.release, {
      workload: what.workload,
      namespace: what.namespace,
      target: what.target ?? null,
    }),
  },
];

export function AppUnpinFlow({
  target,
  ask,
  onCheckStatus,
  onClose,
  prepare,
}: AppUnpinFlowProps): ReactNode {
  const scope = useScope();
  const info = usePlatform();
  const startPrepare = prepare ?? opStartAppUnpinPrepare;
  const prepareRead = useRead<AppUnpinPrepared>();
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

  const discardIfReady = useCallback((prepared: AppUnpinPrepared): void => {
    if (prepared.prepare !== 'ready') return;
    opDiscard(prepared.plan.opId).catch(reportUnlessLocked(`op_discard ${prepared.plan.opId}`));
  }, []);

  // The form, as the wire carries it (generated/AppUnpinForm): the route's explicit target,
  // the read's own registration name and the subject's exact workload — and nothing else.
  // No namespace, no annotation, no old pin, no manager: the native review derives every
  // resolved fact from the cluster's own answers.
  const form = useCallback(
    (): AppUnpinForm => ({
      target,
      registration: ask.registration,
      workload: ask.workload,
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
    // the same registration. The measured no-op is its own shown end — no plan, nothing
    // runnable — and a refusal is worded and shown with nothing held.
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
    if (prepared.prepare === 'already_unpinned') {
      setOutcome({
        unpin: 'not_pinned',
        workload: prepared.workload,
        namespace: prepared.namespace,
      });
      return;
    }
    showFailure(plainError(preparedUnpinRefusalLine(prepared)));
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
    switch (what.unpin) {
      case 'released':
        return what.release.release === 'requested'
          ? `The release of workload ${what.workload} (namespace ${what.namespace}) was accepted as a request. What the workload runs next is its reconcile’s own answer afterwards — this receipt is not a completed rollout, and no image is claimed to have moved. Check status reads the workload as it answers now.`
          : `The release of workload ${what.workload} (namespace ${what.namespace}) ended without an accepted release. What answered is the receipt below — Check status reads the workload as it answers now.`;
      case 'already_unpinned':
        return `Workload ${what.workload} (namespace ${what.namespace}) measured not pinned when the run re-read it: there was nothing to release, and nothing was written.`;
      case 'not_pinned':
        return `Workload ${what.workload} (namespace ${what.namespace}) was measured not pinned: there is no pin to release, and no plan was prepared. Nothing was written.`;
      case 'refused':
        return noUnpinExecutionLine(what.why);
      case 'unreadable':
        return RESULT_UNREADABLE;
      default: {
        const rest: never = what;
        return rest;
      }
    }
  };

  const sub = (what: Outcome): string | undefined => {
    switch (what.unpin) {
      case 'released':
        return what.release.release === 'requested' ? undefined : 'Not an accepted release';
      case 'already_unpinned':
      case 'not_pinned':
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
          title="Preparing the unpin review"
          width={520}
          onClose={onClose}
          footer={<Button onClick={onClose}>Cancel</Button>}
        >
          <p style={{ margin: 0 }} role="note">
            The pin review of {ask.registration}’s workload {ask.workload} is being read against{' '}
            {target} — nothing is written while it is prepared.
          </p>
        </Modal>
      )}
      {plan !== null && (
        <PlanConfirm
          view={plan}
          title={plan.title}
          confirmLabel="Release the pin"
          auth={info.auth}
          body={
            <>
              <p style={{ margin: 0 }}>
                The release runs on target {plan.target} against registration {ask.registration}.
                The exact change is listed below, as the review holds it — one guarded sparse apply,
                nothing beside it.
              </p>
              <p style={{ margin: 0 }}>
                Only workload “{ask.workload}” is addressed: releasing its pin lets it follow its
                tag again — the images it rolls to are the reconcile’s own answer afterwards, and
                nothing beside the pin is touched.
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
          title={ranTitle.current === '' ? 'Unpin result' : ranTitle.current}
          sub={sub(outcome)}
          width={720}
          onClose={closeOutcome}
          footer={
            <>
              <Button onClick={() => onCheckStatus()}>Check status</Button>
              <Button onClick={closeOutcome}>Close</Button>
            </>
          }
        >
          <div style={{ display: 'grid', gap: 12 }}>
            <p style={{ margin: 0 }} role="note">
              {headline(outcome)}
            </p>
            {outcome.unpin === 'released' && (
              <DataTable<ReceiptFactRow>
                label="Unpin receipt"
                columns={RECEIPT_COLUMNS}
                rows={releaseRows(outcome)}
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
          title={failure.change ?? 'Un-pin'}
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
                  whose facts may be stale — closes, this exact target, registration and
                  workload are reread, and nothing is re-executed or resent. */}
              <Button onClick={() => onCheckStatus()}>Check status</Button>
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
