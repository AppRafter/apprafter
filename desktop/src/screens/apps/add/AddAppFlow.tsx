// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Add-application wizard's owner (WI-1086): the Applications list's "Add application"
// opens it, and this component joins WI-1082's form to the real registration path — the
// review press becomes the prepare read (WI-1085's `op_start_app_add_prepare`, the exact
// user-editable form), a ready answer's bounded review is HELD on this overlay's scope and
// confirmed ONCE through the generic PlanConfirm, and the run's typed result
// (`RegistrationApplied`) is decoded here: `created` is the ONE success (toast, read-only
// list refresh, the exact readback beside it — WI-1164 —, close; WI-1165: when the
// coverage notice fired, its concrete remedy is a PERSISTENT receipt instead of the toast
// alone, and the exact readback waits for that receipt's acknowledgement — the notice is
// shown first, the drill-in only after it); `already_exists`, `unknown` and `refused` are
// verdicts, never
// successes and never retries — they show in their own words and leave the wizard open, so
// an occupied name can be corrected and reviewed again, and an UNKNOWN outcome's dialog
// offers the one read-only way on: Check Applications, which closes the stale form and
// hands the host the EXACT derived registration — target, Argo CD name, reviewed
// AppProject (WI-1164) — so its scoped query reads that exact object in that exact
// project's scope; nothing re-executes. The readback for known-enough verdicts is the
// read-only list refresh: the host's own query re-reads, nothing is resent.
//
// A selected checkout is re-read freshly through the SAME owned port just before the
// prepare (`localRefusalOf`): a manifest that now reads missing or no-workload is never
// submitted, a namespace that disagrees with the manifest and an explicitly selected
// environment outside its declared keys are refused (the CLI's own local path refuses
// both), and a manifest that cannot be checked gets the CLI's acknowledged manual
// continuation — an explicit "Review without manifest facts" for exactly that selection,
// never a silent submit and never a claim of validation. A remote review rides as typed:
// the reachability choice is the operator's.
//
// Where each verdict shows: a refusal before anything ran (the form gate, the prepare's
// typed ends, the review-time checks, a failed or cancelled prepare read) shows in a small
// dialog over the wizard — nothing was submitted, and the draft stands. A RUN's end that
// is not a success goes through useShownFailure, so a lock while it shows keeps the line
// for after the unlock (WI-483) — an unknown outcome must survive it; the generic
// PlanConfirm/startPlan away path words the same results honestly for a screen that went
// entirely (ipc/plans.ts `awayLineOfResult`).
//
// The local Generate mount (`generate`) is the real native generator's command surface
// (WI-1089/WI-1091): the wizard asks it with the exact selected folder and a ONE-USE
// reinspection callback bound to that selection, and the flow mounts the real Generate
// modal (GenerateManifest) on the press — a confirmed write (a partial result included)
// may call it once to ask the form's existing port for a fresh read of the same folder
// and remote. Absent, the wizard shows no Generate at all — never a stand-in.
import { type ReactNode, useEffect, useMemo, useRef, useState } from 'react';
import { Button } from '../../../components/Button';
import { ErrorPanel } from '../../../components/ErrorPanel';
import { Modal } from '../../../components/Modal';
import { PlanConfirm } from '../../../components/PlanConfirm';
import { useToast } from '../../../components/Toast';
import { opDiscard, opStartAppAddPrepare } from '../../../ipc/api';
import type { AddHints } from '../../../ipc/generated/AddHints';
import type { AppAddForm } from '../../../ipc/generated/AppAddForm';
import type { AppAddPrepared } from '../../../ipc/generated/AppAddPrepared';
import { CORE_ERROR_CODES } from '../../../ipc/generated/core-errors';
import type { OpId } from '../../../ipc/generated/OpId';
import type { PlanView } from '../../../ipc/generated/PlanView';
import type { RegistrationApplied } from '../../../ipc/generated/RegistrationApplied';
import type { RegistrationNotice } from '../../../ipc/generated/RegistrationNotice';
import type { JsonValue } from '../../../ipc/generated/serde_json/JsonValue';
import type { UiError } from '../../../ipc/generated/UiError';
import { holdPlan } from '../../../ipc/heldPlans';
import { reportUnlessLocked } from '../../../ipc/plans';
import { usePlatform } from '../../../state/platform';
import { useRead } from '../../../state/read';
import { useScope } from '../../../state/scope';
import { useShownFailure } from '../../../state/shownFailure';
import { AddAppWizard } from './AddAppWizard';
import { GenerateManifest } from './GenerateManifest';
import type { AddHintsAsk, AddHintsInspect } from './hints';
import type {
  AddAppReviewArgs,
  ManifestUnavailableWhy,
  ManifestUnreadableWhy,
  RegistrationReadback,
  SourceInspect,
  SourceInspectAsk,
  SourceRead,
} from './model';
import { registrationNameOf } from './model';
import type { ScaffoldWires } from './scaffold';
import type { NoticeReceiptWords } from './words';
import {
  appliedFailureLine,
  appliedOf,
  appliedToastMessage,
  noticeReceiptWords,
  plainError,
  preparedRefusalLine,
} from './words';

export interface AddAppFlowProps {
  /** The explicit target the registration is prepared against and read back from. */
  readonly target: string;
  /** The owner's checkout read (the host's port over the real client, WI-1088). */
  readonly inspect: SourceInspect;
  /**
   * The registration readback: the host's own app-list query reads again — read-only,
   * never a resend of the plan. Asked when the verdict's answer is known enough for the
   * list to carry it (created; already exists). An UNKNOWN outcome refreshes only through
   * the verdict dialog's acknowledged Check Applications action — never automatically,
   * never by resending anything.
   */
  readonly refreshList: () => void;
  /**
   * The exact readback on the ONE success (WI-1164): the created registration's
   * facts — target, derived Argo CD name, reviewed AppProject — handed to the host,
   * which reads that exact registration in that exact project's scope beside the
   * toast. When the coverage notice fired (WI-1165), the persistent receipt stands
   * FIRST and this runs only on its acknowledgement — never past an unread receipt.
   * Unwired, the flow closes on its own (the plain accepted end).
   */
  readonly onRegistered?: ((readback: RegistrationReadback) => void) | undefined;
  /**
   * The uncertain verdict's acknowledged way on (WI-1164): Check Applications hands the
   * host the EXACT registration the review derived — target, derived Argo CD name and
   * reviewed AppProject — so the host reads that exact registration in that exact
   * project's scope (its own scoped query, never a resend; the spent plan cannot run
   * again). Unwired, the button keeps the plain fallback: close the stale form and let
   * the list read again.
   */
  readonly onCheckApplications?: ((readback: RegistrationReadback) => void) | undefined;
  /**
   * The prepare read's one wire method, as `api.opStartAppAddPrepare` implements it;
   * the host passes the real client, a test its own.
   */
  readonly prepare?: ((form: AppAddForm) => Promise<OpId>) | undefined;
  /**
   * The local Generate mount's real command surface (WI-1091): `add_scaffold_suggest`
   * beside `add_scaffold_prepare` over the owner's ReadIds and the existing `read_cancel`,
   * as `ScaffoldWires` holds it. The flow builds the wizard's `GenerateEntry` from it —
   * asked with the wizard's exact selected folder and the ONE-USE reinspection callback
   * bound to that selection — and mounts the real Generate modal on the press: a
   * cancellation with no write calls nothing; a confirmed write (a partial result
   * included) asks the form's existing port for one fresh read of the same folder and
   * remote. Absent, the wizard shows no Generate at all — never a stand-in.
   */
  readonly generate?: ScaffoldWires | undefined;
  /**
   * The form's best-effort target hints (WI-1163): the owner's port over the real
   * `app_add_hints` — asked ONCE per mount with this route's target, retired (the
   * ask's own cancel) when the mount goes. The typed answer's halves ride the
   * wizard as plain facts (namespace suggestions beside the free field; the
   * PlatformStack's default environment as a suggestion only); a refusal or an
   * unavailable half is no error and no claim — absent hints block nothing, and
   * the hints ride beside the prepare, never as its prerequisite. Unwired, the
   * form shows no hints at all — never a stand-in (the plain accepted end).
   */
  readonly hints?: AddHintsInspect | undefined;
  readonly onClose: () => void;
}

/**
 * Why a local selection's review does not start — or may start only ACKNOWLEDGED — from
 * one FRESH read of the same folder and remote. The wizard's own read may be stale — the
 * folder, its HEAD or its manifest may have moved since — so the check runs on what the
 * checkout answers NOW, through the owner's port (a real owned `addSourceInspect`,
 * cancellable, never a cached stamp). The verdicts:
 *
 *  · `refusal` — a hard no, nothing submitted: a manifest that now reads missing or
 *    no-workload is never a checkout registration; a namespace the manifest declares must
 *    agree with the form's; an explicitly selected environment must be one of the declared
 *    keys (empty declares base only — any explicit environment refuses).
 *  · `unchecked` — the CLI's acknowledged manual continuation (cue unavailable, or the
 *    present manifest could not be evaluated): the review may go on, but only through the
 *    explicit "Review without manifest facts" offer — never silently, and never with a
 *    word that the manifest was checked or validated.
 *  · `ok` — the facts agree; the prepare starts.
 */
export type LocalRefusal =
  | { readonly kind: 'ok' }
  | { readonly kind: 'refusal'; readonly why: string }
  | { readonly kind: 'unchecked'; readonly why: string };

export function localRefusalOf(args: AddAppReviewArgs, read: SourceRead): LocalRefusal {
  const manifest = read.manifest;
  if (manifest.kind === 'missing') {
    return {
      kind: 'refusal',
      why: 'The folder reads no manifest now: a checkout without one is never submitted. Generate it, choose another folder, or register from a Git URL.',
    };
  }
  if (manifest.kind === 'no-workload') {
    return {
      kind: 'refusal',
      why: 'The folder reads a manifest with no AppRafter workload: it is not a checkout registration. Register from a Git URL instead.',
    };
  }
  if (manifest.kind === 'unavailable') {
    return {
      kind: 'unchecked',
      why: `The manifest could not be re-checked: ${UNAVAILABLE_WHY[manifest.why]}`,
    };
  }
  if (manifest.kind === 'unreadable') {
    return {
      kind: 'unchecked',
      why: `The manifest could not be read: ${UNREADABLE_WHY[manifest.why]}`,
    };
  }
  const declared = manifest.facts.namespace;
  if (declared !== null && declared !== args.namespace) {
    return {
      kind: 'refusal',
      why: `The manifest declares namespace ${declared}, but the form's destination namespace is ${args.namespace}. A checkout registration needs them to agree; where none is declared, the destination namespace applies.`,
    };
  }
  if (args.env !== null && !manifest.facts.environments.includes(args.env)) {
    const keys =
      manifest.facts.environments.length === 0
        ? 'none — the workload is base only'
        : manifest.facts.environments.join(', ');
    return {
      kind: 'refusal',
      why: `Environment ${args.env} is not among the manifest's declared environments (${keys}). Nothing was submitted.`,
    };
  }
  return { kind: 'ok' };
}

/** Why the manifest read could not run at all, in one clause. */
const UNAVAILABLE_WHY: Record<ManifestUnavailableWhy, string> = {
  'no-cue': 'cue is not available on this machine.',
  'invalid-selection': 'the selection is not a usable manifest folder.',
  'unreadable-folder': 'the selected folder could not be read.',
};

/** Why a present manifest cannot be evaluated, in one clause. */
const UNREADABLE_WHY: Record<ManifestUnreadableWhy, string> = {
  'link-out-of-selection': 'a manifest entry links outside the selected folder.',
  'unreadable-input': 'a manifest input could not be read from disk.',
  'empty-bundle': 'the manifest bundle holds no CUE to evaluate.',
  'cue-unavailable': 'cue could not be run at all.',
  'cue-failed': 'cue ran and refused the manifest.',
  'cue-timed-out': 'the cue evaluation exceeded its bound and was stopped.',
};

/** A prepare read the review cancelled: nothing was prepared, nothing will be. */
const PREPARE_CANCELLED =
  'The review was cancelled before it finished; nothing was prepared and nothing was written.';

/** The plan ran completed, but its result is not the typed registration answer. */
const RESULT_UNREADABLE =
  'The plan ran, but its result was not the registration’s typed answer. Nothing is claimed here — check the Applications list.';

export function AddAppFlow({
  target,
  inspect,
  refreshList,
  onRegistered,
  onCheckApplications,
  prepare,
  generate,
  hints,
  onClose,
}: AddAppFlowProps): ReactNode {
  const scope = useScope();
  const info = usePlatform();
  const toast = useToast();
  const startPrepare = prepare ?? opStartAppAddPrepare;
  const prepareRead = useRead<AppAddPrepared>();
  const [checking, setChecking] = useState(false);
  const [plan, setPlan] = useState<PlanView | null>(null);
  // The CUE-unavailable continuation's ask: the fresh re-read said the manifest could not
  // be checked, and the CLI's manual path is offered ONCE for exactly this selection —
  // acknowledge and review without manifest facts, or go back (Git URL, another folder).
  const [manifestAsk, setManifestAsk] = useState<{
    readonly args: AddAppReviewArgs;
  } | null>(null);
  // The exact registration THIS held plan was prepared from (WI-1164): the created
  // toast names its target/name/project, and the uncertain verdict's Check Applications
  // hands exactly these facts to the host's scoped readback — never a re-derive from a
  // form that may since have changed, never a guess at a sibling.
  const reviewed = useRef<RegistrationReadback | null>(null);
  // WI-1165: the coverage notice's persistent receipt — a created write whose present-mode
  // rule fired keeps its concrete remedy on screen until the operator dismisses it; the
  // wizard (and the close) wait for that dismissal, so the guidance cannot scroll away
  // with a toast.
  const [noticeReceipt, setNoticeReceipt] = useState<{
    readonly name: string;
    readonly notice: RegistrationNotice;
  } | null>(null);
  // The verdict dialog's read-only follow-up: an UNKNOWN outcome (or a result that could
  // not be decoded) may have written — the honest way on is the Applications list, not
  // the stale form and never a re-execute.
  const [checkNext, setCheckNext] = useState(false);
  const [failure, showFailure] = useShownFailure();
  const alive = useRef(false);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
      // The mount's last act: the fresh re-read this flow owned, if any, is cancelled —
      // the port gives the native read's id up, as retirement does.
      reviewAsk.current?.cancel();
    };
  }, []);

  // The flow's own review ask (the fresh re-read): retired when a newer ask replaces it
  // and when this overlay goes — the port gives the native read's id up through
  // read_cancel, exactly as the wizard retires its own.
  const reviewAsk = useRef<SourceInspectAsk | null>(null);
  useEffect(() => scope.onGone(() => reviewAsk.current?.cancel()), [scope]);
  const retireReviewAsk = () => {
    const live = reviewAsk.current;
    reviewAsk.current = null;
    live?.cancel();
  };

  // The form's own hints ask (WI-1163): ONE ask per mount, this route's target,
  // retired with the mount (the ask's own cancel gives the native read's id up).
  // The typed answer rides as plain facts; a refusal — the page's own cancel, a
  // lock, a closed world — is the best-effort end it is: no hints, no error, no
  // claim, and nothing below blocks on them.
  const [targetHints, setTargetHints] = useState<AddHints | null>(null);
  const hintsAsk = useRef<AddHintsAsk | null>(null);
  useEffect(() => {
    if (hints === undefined) return;
    const ask = hints(target);
    hintsAsk.current = ask;
    let live = true;
    ask.answer.then(
      (answer) => {
        if (live && hintsAsk.current === ask) setTargetHints(answer);
      },
      () => {
        // The best-effort end: absent hints block nothing and claim nothing.
      },
    );
    return () => {
      live = false;
      if (hintsAsk.current === ask) hintsAsk.current = null;
      ask.cancel();
    };
  }, [hints, target]);

  // The prepare read's ends that are not an answer: a failure or a cancel of the read
  // itself — nothing ran, nothing was prepared (an answer's own refusals show where the
  // answer lands, below).
  const prepareState = prepareRead.state;
  useEffect(() => {
    if (!alive.current || scope.gone()) return;
    if (prepareState.status === 'failed') showFailure(prepareState.error);
    else if (prepareState.status === 'cancelled') showFailure(plainError(PREPARE_CANCELLED));
  }, [prepareState, scope, showFailure]);

  const form = (args: AddAppReviewArgs): AppAddForm => ({
    target,
    repoUrl: args.repoUrl,
    revision: args.revision,
    directory: args.sourcePath,
    logicalName: args.logicalName,
    project: args.project,
    namespace: args.namespace,
    env: args.env,
    gate: args.gate,
    skipGitCheck: args.gitProbe === 'skip',
  });

  // The Generate press the wizard raises (WI-1091): the exact selected folder beside the
  // wizard's ONE-USE reinspection callback bound to that selection, held in this state
  // while the real Generate modal stands over the wizard. The frame invents no entry when
  // the host wired none — the wizard then shows no Generate at all.
  const [generateAsk, setGenerateAsk] = useState<{
    readonly folder: string;
    readonly reinspect: () => void;
  } | null>(null);
  const onGenerate = useMemo(
    () =>
      generate === undefined
        ? undefined
        : (folder: string, reinspect: () => void): void => {
            if (scope.gone() || !alive.current) return;
            setGenerateAsk({ folder, reinspect });
          },
    [generate, scope],
  );

  /**
   * A ready answer nobody can confirm any more — its run superseded, its screen gone
   * before the answer was taken, this mount unmounted under it — is given up in Rust at
   * once: the held plan is discarded through its own id, never left behind this
   * overlay's life where nothing could confirm or dismiss it.
   */
  const discardIfReady = (prepared: AppAddPrepared): void => {
    if (prepared.prepare !== 'ready') return;
    opDiscard(prepared.plan.opId).catch(reportUnlessLocked(`op_discard ${prepared.plan.opId}`));
  };

  const startReview = async (args: AddAppReviewArgs): Promise<void> => {
    const prepared = await prepareRead.run(
      () => startPrepare(form(args)),
      // The run hands a completed answer over when it is no longer this run's
      // (superseded, or the screen went before the answer was taken): a ready plan in
      // it is discarded here — `useRead.run`'s own unused-result path, not a leak.
      discardIfReady,
    );
    if (prepared === null) return;
    if (!alive.current || scope.gone()) {
      // The answer arrived to a mount or a scope that no longer stands: the plan, if
      // any, goes with them — after the await is exactly when it would silently leak.
      discardIfReady(prepared);
      return;
    }
    // `ready` is the ONE arm with something to confirm: its plan is held on this
    // overlay's scope, so the overlay's going (closed, tab closed, lock) discards it
    // with the same registration. Every other arm is a typed end with nothing applied.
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
      reviewed.current = {
        target,
        registration: registrationNameOf(args.logicalName, args.env),
        project: args.project,
      };
      setPlan(prepared.plan);
      return;
    }
    showFailure(plainError(preparedRefusalLine(prepared, target)));
  };

  const onReview = (args: AddAppReviewArgs): void => {
    if (scope.gone()) return;
    showFailure(null);
    setCheckNext(false);
    if (args.sourceKind === 'local' && args.localPath !== null) {
      // The selection is re-read NOW through the owner's port before anything starts.
      retireReviewAsk();
      setChecking(true);
      const ask = inspect(args.localPath, args.localRemote);
      reviewAsk.current = ask;
      void ask.answer.then(
        (read) => {
          // ONLY a current, owned ask may start a review: a superseded ask's late
          // answer lands nowhere (its retirement already cancelled the native read),
          // and an unmounted flow never submits on facts it can no longer vouch for.
          if (reviewAsk.current !== ask || !alive.current) return;
          reviewAsk.current = null;
          setChecking(false);
          if (scope.gone()) return;
          const verdict = localRefusalOf(args, read);
          if (verdict.kind === 'refusal') showFailure(plainError(verdict.why));
          else if (verdict.kind === 'unchecked') setManifestAsk({ args });
          else void startReview(args);
        },
        () => {
          if (reviewAsk.current !== ask || !alive.current) return;
          reviewAsk.current = null;
          setChecking(false);
          if (scope.gone()) return;
          showFailure(
            plainError(
              'The folder could not be re-read just now, so the review did not start. Press Review again.',
            ),
          );
        },
      );
      return;
    }
    void startReview(args);
  };

  /**
   * The created write's acknowledged end (WI-1164, over WI-1165's receipt): the toast
   * names the exact reviewed registration — derived name, selected target, reviewed
   * AppProject — and the exact readback opens beside it when the host wired it, ONLY
   * while the readback still names this flow's selected target (the binding is
   * re-guarded at the drill-in's moment, the acknowledgement's — the host guards its
   * own side too). No second registration: the spent plan cannot run again, and
   * nothing but this read-only navigation is asked.
   */
  const completeCreated = (verdict: Extract<RegistrationApplied, { applied: 'created' }>): void => {
    toast({
      message: appliedToastMessage(verdict, reviewed.current?.project ?? 'apps', target),
      end: 'done',
    });
    const readback = reviewed.current;
    if (onRegistered !== undefined && readback !== null && readback.target === target) {
      // The host owns the navigation (and the overlay's close through it); the flow
      // adds nothing of its own past the toast and the read-only list refresh.
      onRegistered(readback);
      return;
    }
    onClose();
  };

  /** The confirmed run's end, decoded: the raw result is never shown as success or failure. */
  const applied = (result: JsonValue, ran: PlanView): void => {
    setPlan(null);
    setCheckNext(false);
    const verdict = appliedOf(result);
    // The one success: the toast names THIS reviewed registration — the exact derived
    // name, the selected target and the reviewed AppProject — and the exact readback
    // opens beside it when the host wired it (WI-1164): never a toast asking the
    // operator to go set a filter. The advisory notice rides as what it is — no
    // coverage claim — and stands FIRST (WI-1165): its persistent receipt shows before
    // any drill-in, and only its acknowledgement completes below.
    if (verdict !== null && verdict.applied === 'created') {
      refreshList();
      if (verdict.notice !== null) {
        setNoticeReceipt({ name: verdict.name, notice: verdict.notice });
        return;
      }
      completeCreated(verdict);
      return;
    }
    // A definitive refusal at the write's door changed nothing on this target: no
    // readback, the wizard stands. The refused arm's coverage remedies name the SAME
    // reviewed target, exactly as the prepare-time ones do (WI-1165 review).
    if (verdict !== null && verdict.applied === 'refused') {
      showFailure(plainError(appliedFailureLine(verdict, target)), ran.title);
      return;
    }
    // Already exists: the list reads again — read-only — and shows what is there; the
    // wizard stays, so an occupied name can be corrected and reviewed again.
    if (verdict !== null && verdict.applied === 'already_exists') {
      refreshList();
      showFailure(plainError(appliedFailureLine(verdict)), ran.title);
      return;
    }
    // Unknown, or a completed result that is not the typed answer: nothing is claimed and
    // nothing refreshes on its own — the verdict dialog's read-only Check Applications is
    // the acknowledged way on. It closes this stale form and reads the EXACT derived
    // registration in the EXACT reviewed AppProject's scope; the plan is spent, and
    // nothing re-executes.
    setCheckNext(true);
    showFailure(
      plainError(verdict === null ? RESULT_UNREADABLE : appliedFailureLine(verdict)),
      ran.title,
    );
  };

  const runFailed = (error: UiError, change: string): void => {
    setPlan(null);
    setCheckNext(false);
    // A cancel before the dispatch is provably writeless; said in its own words.
    showFailure(
      error.code === CORE_ERROR_CODES.OP_CANCELLED
        ? plainError('The registration was cancelled; nothing was created.')
        : error,
      change,
    );
  };

  const busy = checking || prepareState.status === 'running';
  // The receipt's words, derived once for the render: the persistent notice's concrete
  // remedy (WI-1165), while the operator has not dismissed it yet.
  const receiptWords =
    noticeReceipt === null
      ? null
      : noticeReceiptWords(noticeReceipt.notice, noticeReceipt.name, target);
  return (
    <>
      <AddAppWizard
        target={target}
        inspect={inspect}
        hints={targetHints}
        onGenerate={onGenerate}
        busy={busy}
        onReview={onReview}
        onClose={onClose}
      />
      {generate !== undefined && generateAsk !== null && (
        <GenerateManifest
          folder={generateAsk.folder}
          reinspect={generateAsk.reinspect}
          wires={generate}
          auth={info.auth}
          onFailed={showFailure}
          onClose={() => setGenerateAsk(null)}
        />
      )}
      {plan !== null && (
        <PlanConfirm
          view={plan}
          title={plan.title}
          confirmLabel="Register application"
          auth={info.auth}
          body={`Create this Argo CD Application on target ${plan.target}.`}
          onDone={(result) => applied(result, plan)}
          onFailed={runFailed}
          onClose={() => setPlan(null)}
        />
      )}
      {noticeReceipt !== null && receiptWords !== null && (
        <Modal
          title={receiptWords.headline}
          sub={receiptWords.gap}
          width={640}
          layer="form"
          onClose={() => setNoticeReceipt(null)}
          footer={
            <Button
              onClick={() => {
                // The receipt's acknowledgement (WI-1165): only now does the exact
                // readback drill in (WI-1164) — the notice was shown first, and the
                // target binding is re-guarded inside at this very moment.
                setNoticeReceipt(null);
                completeCreated({
                  applied: 'created',
                  name: noticeReceipt.name,
                  notice: noticeReceipt.notice,
                });
              }}
            >
              Done
            </Button>
          }
        >
          <NoticeReceiptBody words={receiptWords} />
        </Modal>
      )}
      {manifestAsk !== null && (
        <Modal
          title="The manifest was not checked"
          sub="Reviewing without manifest facts"
          width={640}
          layer="form"
          onClose={() => setManifestAsk(null)}
          footer={
            <>
              {/* The CLI's acknowledged manual continuation, for exactly the selection
                  this ask read: the prepare starts on THESE args, and nothing anywhere
                  claims the manifest was checked or validated. Going back is the other
                  real way out — switch to a Git URL or choose another folder. */}
              <Button
                onClick={() => {
                  const { args } = manifestAsk;
                  setManifestAsk(null);
                  void startReview(args);
                }}
              >
                Review without manifest facts
              </Button>
              <Button onClick={() => setManifestAsk(null)}>Back</Button>
            </>
          }
        >
          <p className="field-hint" role="note">
            The manifest for {manifestAsk.args.localPath} could not be checked, so what the folder
            declares is unknown: no namespace or environment was verified. Go back to switch to a
            Git URL or choose another folder, or review anyway — the review shows exactly what will
            be created, and nothing claims the manifest was validated.
          </p>
        </Modal>
      )}
      {failure !== null && (
        <Modal
          title={failure.change ?? 'Add application'}
          sub={failure.change === null ? 'Nothing was submitted.' : undefined}
          width={640}
          layer="form"
          onClose={() => showFailure(null)}
          footer={
            <>
              {checkNext && (
                // The read-only way on from an unknown: the form — whose facts may be
                // stale — closes, and the exact registration the review derived reads
                // in the exact reviewed AppProject's scope (the host's own scoped
                // query, WI-1164). Nothing is re-executed or resent; the plan is spent,
                // and this asks no plan. Unwired — or the readback no longer naming
                // this flow's selected target — the plain fallback stands: the list
                // reads again.
                <Button
                  onClick={() => {
                    showFailure(null);
                    const readback = reviewed.current;
                    if (
                      onCheckApplications !== undefined &&
                      readback !== null &&
                      readback.target === target
                    ) {
                      onCheckApplications(readback);
                      return;
                    }
                    onClose();
                    refreshList();
                  }}
                >
                  Check Applications
                </Button>
              )}
              <Button onClick={() => showFailure(null)}>Back</Button>
            </>
          }
        >
          <ErrorPanel error={failure.error} />
        </Modal>
      )}
    </>
  );
}

/**
 * The persistent receipt's body (WI-1165): the concrete remedy in the operator's own
 * terms. A conservative setup renders as the numbered walkthrough with the runnable
 * command — `--token` deliberately OMITTED, the terminal's masked prompt collects it —
 * anything repo-derived that is not plainly inert renders as plain labelled facts beside
 * the trusted static command shape, and the docs line always stands.
 */
function NoticeReceiptBody({ words }: { readonly words: NoticeReceiptWords }): ReactNode {
  return (
    <>
      {words.patUrl !== null && (
        <p className="field-hint">
          1. Create the read token at the provider’s own page: <code>{words.patUrl}</code>
          {words.scopes.length > 0 && <> (required access: {words.scopes.join(', ')}).</>}
        </p>
      )}
      <p className="field-hint">
        {words.patUrl !== null ? '2. ' : ''}
        Register it with AppRafter from your terminal — the token is collected by a masked prompt,
        never asked for here:
      </p>
      {words.command !== null ? (
        <pre style={{ margin: 0, whiteSpace: 'pre-wrap', wordBreak: 'break-word' }}>
          {words.command}
        </pre>
      ) : (
        <>
          <pre style={{ margin: 0, whiteSpace: 'pre-wrap', wordBreak: 'break-word' }}>
            {words.commandShape}
          </pre>
          {words.suggestedName !== null && words.urlPrefix !== null && (
            <p className="field-hint">
              For this remote: credential name {words.suggestedName}, URL prefix {words.urlPrefix}.
            </p>
          )}
        </>
      )}
      <p className="field-hint" role="note">
        {words.targetLine}
      </p>
      <p className="field-hint" role="note">
        {words.docs}
      </p>
    </>
  );
}
