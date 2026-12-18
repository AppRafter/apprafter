// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Replace keys… and New recovery key…, plus Finish from an interrupted key change: plan, fresh
// store secret, one question at a time, confirm, progress, and outcome.
import { type ReactNode, type SyntheticEvent, useRef, useState } from 'react';
import { Button } from '../../components/Button';
import { ErrorPanel } from '../../components/ErrorPanel';
import { PasswordField } from '../../components/PasswordField';
import { PlanChanges } from '../../components/PlanChanges';
import { useToast } from '../../components/Toast';
import { Wizard } from '../../components/Wizard';
import * as api from '../../ipc/api';
import { uiErrorOf } from '../../ipc/api';
import { keepEndedAway } from '../../ipc/away';
import { CORE_ERROR_CODES } from '../../ipc/generated/core-errors';
import { DESKTOP_ERROR_CODES } from '../../ipc/generated/errors';
import type { LockSlotKind } from '../../ipc/generated/LockSlotKind';
import type { OpId } from '../../ipc/generated/OpId';
import type { RotateAgain } from '../../ipc/generated/RotateAgain';
import type { RotateAnswered } from '../../ipc/generated/RotateAnswered';
import type { RotatePlan } from '../../ipc/generated/RotatePlan';
import type { RotateQuestionView } from '../../ipc/generated/RotateQuestionView';
import type { UiError } from '../../ipc/generated/UiError';
import { releasePlan } from '../../ipc/heldPlans';
import { sessionScope } from '../../ipc/lifecycle';
import { type Stage, useOperation } from '../../ipc/operations';
import { failureOf, isCancelled, resultOf, startPlan } from '../../ipc/plans';
import { authRefusal, retryLine, useRetryCountdown } from '../../state/auth';
import {
  BACK_TO_SECURITY,
  CONFIRM_HELLO_HERE,
  chosenLine,
  DO_NOT_DROP,
  DROP_CONFIRM,
  DROP_IT,
  derivationsLine,
  dropConfirm,
  FATES_LABEL,
  FINISH_CANCELLED,
  FINISH_NOT_YET,
  finishKeyLine,
  KEEP_EMPTY,
  KEEP_IT,
  KEEP_RECOVERY_FIELD,
  KEEP_RECOVERY_INTRO,
  KEY_CHANGE_CANCELLED,
  KEY_CHANGE_LEAVES,
  type KeyChangeAction,
  keepField,
  keepIntro,
  keepWrong,
  keyDerivations,
  LOCK_DURING_FINISH,
  LOCK_DURING_KEY_CHANGE,
  MAKE_NEW_KEY,
  managesLines,
  NEW_KEY_BODY,
  NEW_KEY_NOT_VALID,
  NEW_KEY_VALID_WHEN_DONE,
  NEW_PASSWORD_CHOSEN,
  NEW_PASSWORD_FIELD,
  NEW_PASSWORD_INTRO,
  NEW_REPEAT_FIELD,
  NOT_YET_CHANGED,
  newKeyIdLine,
  newKeyTypedBack,
  notTheSecret,
  ONLY_RECOVERY_AFTER_DROP,
  OPEN_INTRO,
  OPEN_LABEL,
  openerLabel,
  outcomeLines,
  PLAN_WINDOWS,
  PREVIOUS_SECRETS_MAY_OPEN,
  RECOVERY_WRONG,
  rotateIntro,
  rotateSteps,
  rotateTitle,
  rowLine,
  runLabel,
  storeKeyLine,
  TYPE_A_SECRET,
  TYPE_DROP,
  VAULT_KEY_LINE,
} from '../../state/keyChangeText';
import {
  CONFIRM_FIELD,
  COPIED,
  COPY_GONE,
  COPY_LABEL,
  PASSWORD_HINT,
  PASSWORDS_DIFFER,
  RECOVERY_SHAPED,
  RECOVERY_TITLE,
  recoveryKeyLine,
  SAVED_IT,
  SHOW_AGAIN,
  STARTING,
  shortWarning,
  TYPE_A_PASSWORD,
} from '../../state/lockText';
import { useScope } from '../../state/scope';
import { useShownFailure } from '../../state/shownFailure';

export interface RotateDialogProps {
  readonly opened: KeyChangeAction;
  readonly store: string;
  readonly slots: readonly LockSlotKind[];
  readonly plan: RotatePlan;
  readonly open: (opId: OpId, typed: string) => Promise<RotateQuestionView | null>;
  readonly answer: (opId: OpId, typed: string) => Promise<RotateAnswered>;
  readonly copyKey: (opId: OpId) => Promise<void>;
  readonly keySaved: (opId: OpId) => Promise<void>;
  readonly onDone: () => void;
  readonly onClose: () => void;
}

/** Cancel is honoured until stage 2 ("Writing the new vault") or stage 1 on Finish. */
export function keyChangeCancellableAt(stage: Stage | null, finishing = false): boolean {
  return stage === null || (!finishing && stage.index < 2);
}

/** The word a typed way in is dropped with. */
export const DROP_WORD = 'drop';

type Question = RotateQuestionView;
type KeepQuestion = Extract<Question, { kind: 'keep' }>;

type Phase =
  | { readonly at: 'plan' }
  | { readonly at: 'open' }
  | { readonly at: 'question'; readonly question: Question }
  | { readonly at: 'confirm' }
  | { readonly at: 'run' }
  | { readonly at: 'done'; readonly said: readonly string[] };

const STORE_REFUSALS = new Set<string | null>([
  DESKTOP_ERROR_CODES.AUTH_FAILED,
  DESKTOP_ERROR_CODES.AUTH_BUSY,
  CORE_ERROR_CODES.SECRETS_RECOVERY_KEY_INVALID,
]);

function fieldLine(error: UiError): string | null {
  if (error.code === CORE_ERROR_CODES.SECRETS_PASSWORD_REFUSED) {
    if (error.fields.reason === 'empty') return TYPE_A_PASSWORD;
    if (error.fields.reason === 'recovery_key_shape') return RECOVERY_SHAPED;
    return error.message;
  }
  if (error.code === CORE_ERROR_CODES.SECRETS_RECOVERY_KEY_INVALID) {
    return recoveryKeyLine(error.fields) ?? error.message;
  }
  return null;
}

function againLine(why: RotateAgain, question: Question): string | null {
  switch (why.kind) {
    case 'empty':
      return KEEP_EMPTY;
    case 'wrong':
      return question.kind === 'keep' || question.kind === 'confirm_hello'
        ? keepWrong(question.slot)
        : RECOVERY_WRONG;
    case 'type_drop':
      return TYPE_DROP;
    case 'refused':
      return fieldLine(why.error);
  }
}

function stepOf(phase: Phase, finishing: boolean): number {
  if (phase.at === 'plan') return 0;
  if (phase.at === 'open') return 1;
  if (phase.at === 'question') return 2;
  return finishing ? 2 : 3;
}

function nextLabelOf(phase: Phase, plan: RotatePlan, typed: string, keySaved: boolean): string {
  switch (phase.at) {
    case 'plan':
      return 'Continue';
    case 'open':
      return OPEN_LABEL;
    case 'question':
      if (phase.question.kind === 'keep') return KEEP_IT;
      if (phase.question.kind === 'keep_recovery_key') return typed === '' ? MAKE_NEW_KEY : KEEP_IT;
      if (phase.question.kind === 'new_recovery_key' && !keySaved) return SAVED_IT;
      return 'Continue';
    case 'done':
      return BACK_TO_SECURITY;
    default:
      return runLabel(plan);
  }
}

const noCopy = (event: SyntheticEvent) => event.preventDefault();

export function RotateDialog(p: RotateDialogProps) {
  const scope = useScope();
  const toast = useToast();
  const opId = p.plan.plan.opId;
  const [phase, setPhase] = useState<Phase>({ at: 'plan' });
  const [typed, setTyped] = useState('');
  const [password, setPassword] = useState('');
  const [repeat, setRepeat] = useState('');
  const [saved, setSaved] = useState(false);
  const [typingBack, setTypingBack] = useState(false);
  const [dropping, setDropping] = useState(false);
  const [failedOnce, setFailedOnce] = useState(false);
  const [chosen, setChosen] = useState<readonly string[]>([]);
  const [line, setLine] = useState<string | null>(null);
  const [failure, showFailure] = useShownFailure();
  const error = failure?.error ?? null;
  const [retryIn, startRetry] = useRetryCountdown();
  const [busy, setBusy] = useState(false);
  const ran = useRef(false);
  const keyShown = useRef(false);
  const stage = useOperation(opId)?.stage ?? null;

  const said = () => {
    setLine(null);
    showFailure(null);
  };
  const discard = () => {
    if (ran.current) return;
    releasePlan(opId);
    api.opDiscard(opId).catch((e: unknown) => console.error(`op_discard ${opId} failed:`, e));
  };
  const close = () => {
    discard();
    if (keyShown.current && !ran.current) toast({ message: NEW_KEY_NOT_VALID, end: 'failed' });
    p.onClose();
  };
  const advance = (next: Question | null) => {
    if (next?.kind === 'new_recovery_key' && !keyShown.current) {
      keyShown.current = true;
      const session = sessionScope();
      scope.onGone(() => {
        if (session.gone() && !ran.current) {
          keepEndedAway({ opId: null, text: NEW_KEY_NOT_VALID, failed: true });
        }
      });
    }
    setDropping(false);
    setSaved(false);
    setTypingBack(false);
    setPhase(next === null ? { at: 'confirm' } : { at: 'question', question: next });
  };
  const refused = (reason: unknown) => {
    const failed = uiErrorOf(reason);
    if (!STORE_REFUSALS.has(failed.code)) {
      showFailure(failed);
      return;
    }
    const words = authRefusal(failed, true, 'store');
    if (words.retryInMs !== null) startRetry(words.retryInMs);
    const plain =
      failed.code === DESKTOP_ERROR_CODES.AUTH_FAILED &&
      words.retryInMs === null &&
      failed.fields.exhausted !== true;
    const lines = plain ? [notTheSecret(p.slots)] : words.lines;
    if (lines.length > 0) setLine(lines.join(' '));
  };
  const send = async (question: Question, sent: string, choice: string | null) => {
    setBusy(true);
    try {
      const reply = await p.answer(opId, sent);
      if (reply.kind === 'taken') {
        if (choice !== null) setChosen((was) => [...was, choice]);
        advance(reply.next);
        return;
      }
      const why = reply.why;
      const words = againLine(why, question);
      if (words !== null) setLine(words);
      else if (why.kind === 'refused') showFailure(why.error);
    } catch (reason) {
      showFailure(uiErrorOf(reason));
    } finally {
      setBusy(false);
    }
  };
  const drop = async (question: KeepQuestion) => {
    said();
    setTyped('');
    setDropping(false);
    await send(question, DROP_WORD, chosenLine(question.slot, 'dropped'));
  };
  const answerQuestion = async (question: Question) => {
    said();
    switch (question.kind) {
      case 'new_lock_password': {
        if (password === '') {
          setLine(TYPE_A_PASSWORD);
          return;
        }
        if (password !== repeat) {
          setLine(PASSWORDS_DIFFER);
          return;
        }
        const sent = password;
        setPassword('');
        setRepeat('');
        await send(question, sent, NEW_PASSWORD_CHOSEN);
        return;
      }
      case 'keep': {
        const sent = typed;
        setTyped('');
        const choice = chosenLine(question.slot, sent === DROP_WORD ? 'dropped' : 'kept');
        await send(question, sent, sent === '' ? null : choice);
        return;
      }
      case 'keep_recovery_key': {
        const sent = typed;
        setTyped('');
        await send(question, sent, sent === '' ? null : chosenLine(question.slot, 'kept'));
        return;
      }
      case 'new_recovery_key': {
        if (!typingBack) {
          if (!saved) {
            setBusy(true);
            try {
              await p.keySaved(opId);
              setSaved(true);
            } catch (reason) {
              showFailure(uiErrorOf(reason));
              return;
            } finally {
              setBusy(false);
            }
          }
          setTypingBack(true);
          return;
        }
        const sent = typed;
        setTyped('');
        await send(question, sent, newKeyTypedBack(question.newKey.slotId));
        return;
      }
      case 'confirm_hello':
        return;
    }
  };
  const run = async () => {
    said();
    setPhase({ at: 'run' });
    setBusy(true);
    try {
      const started = await startPlan(opId, undefined, {
        title: p.plan.plan.title,
        shown: () => !scope.gone(),
      });
      ran.current = true;
      releasePlan(opId);
      const words = outcomeLines(resultOf(await started.ended), p.opened);
      p.onDone();
      setPhase({ at: 'done', said: words });
    } catch (reason) {
      if (isCancelled(reason)) {
        toast({
          message: p.plan.finishing ? FINISH_CANCELLED : KEY_CHANGE_CANCELLED,
          end: 'failed',
        });
        p.onDone();
        p.onClose();
        return;
      }
      showFailure(failureOf(reason), ran.current ? p.plan.plan.title : undefined);
      if (ran.current) p.onDone();
    } finally {
      setBusy(false);
    }
  };
  const next = async () => {
    if (phase.at === 'plan') {
      said();
      setPhase({ at: 'open' });
    } else if (phase.at === 'open') {
      said();
      if (typed === '') {
        setLine(TYPE_A_SECRET);
        return;
      }
      const sent = typed;
      setTyped('');
      setBusy(true);
      try {
        advance(await p.open(opId, sent));
      } catch (reason) {
        setFailedOnce(true);
        refused(reason);
      } finally {
        setBusy(false);
      }
    } else if (phase.at === 'question') {
      await answerQuestion(phase.question);
    } else if (phase.at === 'confirm') {
      await run();
    } else if (phase.at === 'done') {
      p.onClose();
    }
  };

  const back =
    phase.at === 'open'
      ? () => {
          said();
          setTyped('');
          setPhase({ at: 'plan' });
        }
      : undefined;

  const warning = shortWarning(password);
  const typedField = (label: string, isPassword: boolean) => (
    <PasswordField
      key={label}
      label={label}
      value={typed}
      onChange={(value) => {
        setTyped(value);
        said();
      }}
      {...(isPassword && { mono: false })}
      readOnly={busy}
    />
  );
  const questionBody = (question: Question): ReactNode => {
    switch (question.kind) {
      case 'new_lock_password':
        return (
          <>
            <p>{NEW_PASSWORD_INTRO}</p>
            <PasswordField
              label={NEW_PASSWORD_FIELD}
              value={password}
              onChange={(value) => {
                setPassword(value);
                said();
              }}
              hint={warning === null ? PASSWORD_HINT : <span data-tone="warn">{warning}</span>}
              mono={false}
              readOnly={busy}
            />
            <PasswordField
              label={NEW_REPEAT_FIELD}
              value={repeat}
              onChange={(value) => {
                setRepeat(value);
                said();
              }}
              mono={false}
              readOnly={busy}
            />
          </>
        );
      case 'keep':
        return (
          <>
            <p>{keepIntro(question.slot)}</p>
            {question.onlyRecoveryAfterDrop && <p data-tone="warn">{ONLY_RECOVERY_AFTER_DROP}</p>}
            {typedField(keepField(question.slot.kind), true)}
            {dropping ? (
              <div className="lock-run">
                <p data-tone="warn">{dropConfirm(question.slot)}</p>
                <Button
                  size={28}
                  variant="danger"
                  disabled={busy}
                  onClick={() => {
                    void drop(question);
                  }}
                >
                  {DROP_CONFIRM}
                </Button>
                <Button size={28} disabled={busy} onClick={() => setDropping(false)}>
                  {DO_NOT_DROP}
                </Button>
              </div>
            ) : (
              <Button
                size={26}
                variant="ghost"
                disabled={busy}
                onClick={() => {
                  said();
                  setDropping(true);
                }}
              >
                {DROP_IT}
              </Button>
            )}
          </>
        );
      case 'keep_recovery_key':
        return (
          <>
            <p>{KEEP_RECOVERY_INTRO}</p>
            {typedField(KEEP_RECOVERY_FIELD, false)}
          </>
        );
      case 'new_recovery_key':
        return typingBack ? (
          <>
            {typedField(CONFIRM_FIELD, false)}
            <Button
              size={26}
              variant="ghost"
              onClick={() => {
                said();
                setTyped('');
                setTypingBack(false);
              }}
            >
              {SHOW_AGAIN}
            </Button>
          </>
        ) : (
          <>
            <p data-tone="warn">{NEW_KEY_VALID_WHEN_DONE}</p>
            <p>{NEW_KEY_BODY}</p>
            <p>{newKeyIdLine(question.newKey.slotId)}</p>
            <figure
              className="recovery-key"
              aria-label={RECOVERY_TITLE}
              onCopy={noCopy}
              onCut={noCopy}
              onContextMenu={noCopy}
            >
              {question.newKey.recoveryKey}
            </figure>
            {saved ? (
              <p>{COPY_GONE}</p>
            ) : (
              <Button
                size={28}
                onClick={() => {
                  said();
                  p.copyKey(opId).then(
                    () => toast({ message: COPIED }),
                    (reason: unknown) => showFailure(uiErrorOf(reason)),
                  );
                }}
              >
                {COPY_LABEL}
              </Button>
            )}
          </>
        );
      case 'confirm_hello':
        return <p data-tone="warn">{CONFIRM_HELLO_HERE}</p>;
    }
  };

  let body: ReactNode = null;
  switch (phase.at) {
    case 'plan':
      body = (
        <>
          <p>{rotateIntro(p.plan, p.store)}</p>
          {!p.plan.finishing && (
            <ul className="lock-limits" aria-label={FATES_LABEL}>
              {p.plan.rows.map((row) => (
                <li key={row.slot.id} data-tone={row.fate.fate === 'dropped' ? 'warn' : 'neutral'}>
                  {rowLine(row)}
                </li>
              ))}
            </ul>
          )}
          {!p.plan.finishing && <p>{VAULT_KEY_LINE}</p>}
          <p>{p.plan.finishing ? finishKeyLine(p.plan.storeKey) : storeKeyLine(p.plan.storeKey)}</p>
          {!p.plan.finishing && <p>{derivationsLine(keyDerivations(p.plan))}</p>}
          {!p.plan.finishing && managesLines(p.plan.rows).map((line) => <p key={line}>{line}</p>)}
          <p>{PLAN_WINDOWS}</p>
          <p>{KEY_CHANGE_LEAVES}</p>
        </>
      );
      break;
    case 'open':
      body = (
        <>
          <p>{OPEN_INTRO}</p>
          {typedField(openerLabel(p.slots), true)}
          {p.plan.finishing && failedOnce && <p>{PREVIOUS_SECRETS_MAY_OPEN}</p>}
          {retryIn !== null && <p className="lock-line">{retryLine(retryIn)}</p>}
        </>
      );
      break;
    case 'question':
      body = questionBody(phase.question);
      break;
    case 'confirm':
      body = (
        <>
          <p>{p.plan.finishing ? FINISH_NOT_YET : NOT_YET_CHANGED}</p>
          {chosen.length > 0 && (
            <ul className="lock-limits">
              {chosen.map((choice) => (
                <li key={choice}>{choice}</li>
              ))}
            </ul>
          )}
          <PlanChanges changes={p.plan.plan.changes} />
          <p>{p.plan.finishing ? LOCK_DURING_FINISH : LOCK_DURING_KEY_CHANGE}</p>
        </>
      );
      break;
    case 'run':
      body = (
        <div className="lock-run">
          <p role="status" aria-live="polite">
            {stage === null ? STARTING : `${stage.title}…`}
          </p>
          <Button
            size={28}
            disabled={!busy || !keyChangeCancellableAt(stage, p.plan.finishing)}
            onClick={() => {
              api
                .opCancel(opId)
                .catch((e: unknown) => console.error(`op_cancel ${opId} failed:`, e));
            }}
          >
            Cancel
          </Button>
        </div>
      );
      break;
    case 'done':
      body = (
        <div className="lock-notes">
          {phase.said.map((words) => (
            <p key={words}>{words}</p>
          ))}
        </div>
      );
      break;
  }

  const nextDisabled =
    (phase.at === 'open' && (typed === '' || retryIn !== null)) ||
    (phase.at === 'question' && phase.question.kind === 'confirm_hello') ||
    (phase.at === 'question' &&
      phase.question.kind === 'new_recovery_key' &&
      typingBack &&
      typed.trim() === '') ||
    (phase.at === 'run' && !busy);

  return (
    <Wizard
      title={rotateTitle(p.plan)}
      steps={rotateSteps(p.plan)}
      step={stepOf(phase, p.plan.finishing)}
      {...(back !== undefined && { onBack: back })}
      nextLabel={nextLabelOf(phase, p.plan, typed, saved || typingBack)}
      nextDisabled={nextDisabled}
      busy={busy}
      onNext={() => {
        void next();
      }}
      onClose={close}
    >
      {body}
      {line !== null && (
        <p className="lock-line" role="alert">
          {line}
        </p>
      )}
      {error !== null && <ErrorPanel error={error} />}
    </Wizard>
  );
}
