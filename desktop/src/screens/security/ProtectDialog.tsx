// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Protect secrets (D.4a §3.14; D.4b §7.2): five steps in the wizard frame:
// (1) what it does, what it stops and what it does not (honest + separate user) + timeout;
// (2) How it opens — this computer's everyday way (account password) or a separate lock
//     password, with fallback reason (B88), back-off hold without preselection (B74), empty
//     fallback (B75), one check per dialog run (B37), slot cost notes (B61/Q1/B70/B76), and
//     short-password prompt (B2);
// (3) recovery key + its slot id warning (B80), Copy done only by Rust (O12);
// (4) typed-back confirmation (T25);
// (5) run, Cancel offered until cache re-encryption starts (§3.9).
import { type ReactNode, type SyntheticEvent, useEffect, useRef, useState } from 'react';
import { Button } from '../../components/Button';
import { ChoiceCardGroup } from '../../components/ChoiceCardGroup';
import { ErrorPanel } from '../../components/ErrorPanel';
import { PasswordField } from '../../components/PasswordField';
import { PlanChanges } from '../../components/PlanChanges';
import { TextField } from '../../components/TextField';
import { useToast } from '../../components/Toast';
import { Wizard } from '../../components/Wizard';
import * as api from '../../ipc/api';
import { uiErrorOf } from '../../ipc/api';
import { CORE_ERROR_CODES } from '../../ipc/generated/core-errors';
import type { LockOnPlan } from '../../ipc/generated/LockOnPlan';
import type { LockOnWayArg } from '../../ipc/generated/LockOnWayArg';
import type { LockOnWays } from '../../ipc/generated/LockOnWays';
import type { OpId } from '../../ipc/generated/OpId';
import type { PasswordAdvice } from '../../ipc/generated/PasswordAdvice';
import type { UiError } from '../../ipc/generated/UiError';
import { holdPlan, releasePlan } from '../../ipc/heldPlans';
import { type Stage, useOperation } from '../../ipc/operations';
import { failureOf, isCancelled, resultOf, startPlan } from '../../ipc/plans';
import { authRefusal, retryLine, useRetryCountdown } from '../../state/auth';
import {
  ACCOUNT_CHECK_ONCE_NOTE,
  ACCOUNT_PASSWORD_FIELD,
  ACCOUNT_PASSWORD_WAY_LABEL,
  ACCOUNT_PASSWORD_WAY_SUB,
  ADD_ANYWAY,
  AGENT_NOTE,
  AT_REST,
  BACKOFF_PICK_OTHER_HINT,
  CONFIRM_FIELD,
  COPIED,
  COPY_GONE,
  COPY_LABEL,
  EMPTY_ACCOUNT_PASSWORD_FALLBACK_LINE,
  EMPTY_ACCOUNT_PASSWORD_HINT,
  HOW_IT_OPENS_TITLE,
  LOCK_PASSWORD_WAY_LABEL,
  LOCK_PASSWORD_WAY_SUB,
  noReset,
  PASSWORD_FIELD,
  PASSWORD_HINT,
  PASSWORDS_DIFFER,
  PROTECT_BUTTON,
  PROTECT_CANCELLED,
  PROTECT_STEPS,
  PROTECT_TITLE,
  protectedSummary,
  protectIntro,
  protectOutcome,
  RECOVERY_BODY,
  RECOVERY_SHAPED,
  RECOVERY_TITLE,
  REPEAT_FIELD,
  RESTART_NOTE,
  recoveryKeyLine,
  recoverySlotIdLine,
  SAVED_IT,
  SHOW_AGAIN,
  SLOT_NOTE_LINES,
  STARTING,
  shortAccountPasswordAsk,
  shortWarning,
  TYPE_A_PASSWORD,
  USE_SEPARATE_LOCK_PASSWORD,
  WAY_FALLBACK_LINES,
} from '../../state/lockText';
import { useScope } from '../../state/scope';
import { useShownFailure } from '../../state/shownFailure';
import { initialProtectWay, planMatchesChoice } from './ways';

export interface ProtectDialogProps {
  /** The store's root as the app shows it (`~/.config/apprafter`). */
  readonly store: string;
  /** An earlier Protect stopped before it wrote the vault: its recovery key is void (G13). */
  readonly restart: boolean;
  /** D.4b §7.2: what Protect's "How it opens" step offers before anything is asked. */
  readonly ways?: LockOnWays | undefined;
  /** `op_plan_lock_on`: the plan for the chosen way, and the recovery key to show once. */
  readonly plan: (
    way: LockOnWayArg,
    secret: string,
    timeoutMinutes?: number | null,
  ) => Promise<LockOnPlan>;
  /** `op_recovery_key_saved`: Rust takes its copy off the clipboard and copies the key no more. */
  readonly keySaved: (opId: OpId) => Promise<void>;
  /** `op_confirm_recovery_key`: Rust compares the whole key, typed back (T25). */
  readonly confirmKey: (opId: OpId, typed: string) => Promise<void>;
  /** `copy_recovery_key`: Rust copies the key it holds (O12). */
  readonly copyKey: (opId: OpId) => Promise<void>;
  /** It ran (or was cancelled): what the Security page shows may have changed. */
  readonly onDone: () => void;
  readonly onClose: () => void;
}

/** §3.9: Cancel is honoured until the run's third stage, "Re-encrypting cached secrets", starts. */
export function cancellableAt(stage: Stage | null): boolean {
  return stage === null || stage.index < 3;
}

/** A refusal the page says under its field, or `null` for one shown as an error. */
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

/** No operation yet: `useOperation` of an id Rust never gives. */
const NO_OP: OpId = -1;

/** The web view offers no copy of the key (ADR 0068 §3, O12): only Rust's Copy. */
const noCopy = (event: SyntheticEvent) => event.preventDefault();

function waitSecsMs(error: UiError | null): number | null {
  if (error === null) return null;
  const retryInMs = error.fields.retryInMs;
  if (typeof retryInMs === 'number' && Number.isFinite(retryInMs) && retryInMs > 0) {
    return retryInMs;
  }
  const waitSecs = error.fields.waitSecs;
  if (typeof waitSecs === 'number' && Number.isFinite(waitSecs) && waitSecs > 0) {
    return waitSecs * 1000;
  }
  return null;
}

export function ProtectDialog(p: ProtectDialogProps) {
  const scope = useScope();
  const toast = useToast();
  const [step, setStep] = useState(0);
  const [saved, setSaved] = useState(false);
  const [choice, setChoice] = useState<LockOnWayArg | null>(() => initialProtectWay(p.ways));
  const [everydaySpent, setEverydaySpent] = useState(false);
  const [fallbackBanner, setFallbackBanner] = useState<string | null>(null);
  const [pendingShort, setPendingShort] = useState<PasswordAdvice | null>(null);
  const [password, setPassword] = useState('');
  const [repeat, setRepeat] = useState('');
  const [timeoutDraft, setTimeoutDraft] = useState('');
  const [typed, setTyped] = useState('');
  const [line, setLine] = useState<string | null>(null);
  const [failure, showFailure] = useShownFailure();
  const error = failure?.error ?? null;
  const [held, setHeld] = useState<LockOnPlan | null>(null);
  const [busy, setBusy] = useState(false);
  const ran = useRef(false);
  const [everydayRetryIn, startEverydayRetry] = useRetryCountdown();
  const opId = held?.plan.opId ?? NO_OP;
  const stage = useOperation(opId)?.stage ?? null;

  useEffect(() => {
    const initialWait = waitSecsMs(p.ways?.refused ?? null);
    if (initialWait !== null) startEverydayRetry(initialWait);
  }, [p.ways?.refused, startEverydayRetry]);

  const said = () => {
    setLine(null);
    showFailure(null);
  };
  const fail = (reason: unknown) => {
    const ui = uiErrorOf(reason);
    const under = fieldLine(ui);
    if (under === null) showFailure(ui);
    else setLine(under);
  };
  /** The plan goes, and the password and key it holds in Rust with it; never once it ran. */
  const drop = () => {
    if (held === null || ran.current) return;
    const id = held.plan.opId;
    releasePlan(id);
    api.opDiscard(id).catch((e: unknown) => console.error(`op_discard ${id} failed:`, e));
    setHeld(null);
    setSaved(false);
    setPendingShort(null);
  };
  const close = () => {
    drop();
    p.onClose();
  };

  const run = async (id: OpId) => {
    try {
      const started = await startPlan(id, undefined, {
        title: PROTECT_TITLE,
        shown: () => !scope.gone(),
      });
      ran.current = true;
      releasePlan(id);
      toast({
        message: protectedSummary(protectOutcome(resultOf(await started.ended)), false),
        end: 'done',
      });
      p.onDone();
      p.onClose();
    } catch (reason) {
      if (isCancelled(reason)) {
        toast({ message: PROTECT_CANCELLED, end: 'failed' });
        p.onDone();
        p.onClose();
        return;
      }
      showFailure(failureOf(reason), ran.current ? PROTECT_TITLE : undefined);
      setBusy(false);
    }
  };

  const parseTimeoutMinutes = (): number | null | 'invalid' => {
    const trimmed = timeoutDraft.trim();
    if (trimmed === '') return null;
    if (!/^\d+$/.test(trimmed)) return 'invalid';
    const parsed = Number(trimmed);
    return Number.isSafeInteger(parsed) && parsed >= 1 ? parsed : 'invalid';
  };

  const next = async () => {
    said();
    if (step === 0) {
      if (parseTimeoutMinutes() === 'invalid') {
        setLine('CLI unlock window must be a positive whole number of minutes, or left blank.');
        return;
      }
      setStep(1);
      return;
    }
    if (step === 2 && held !== null) {
      setBusy(true);
      try {
        await p.keySaved(held.plan.opId);
        setSaved(true);
        setStep(3);
      } catch (reason) {
        fail(reason);
      } finally {
        setBusy(false);
      }
      return;
    }
    if (step === 1) {
      if (pendingShort !== null) return;
      if (choice === null) {
        setLine('Choose how this store opens.');
        return;
      }
      if (choice === 'lock_password') {
        if (password === '') {
          setLine(TYPE_A_PASSWORD);
          return;
        }
        if (password !== repeat) {
          setLine(PASSWORDS_DIFFER);
          return;
        }
      } else if (password === '' && !(p.ways?.emptyEntryFallsBack ?? false)) {
        setLine('Type your account password.');
        return;
      }
      setBusy(true);
      const parsedTimeout = parseTimeoutMinutes();
      try {
        const got = await (parsedTimeout === null || parsedTimeout === 'invalid'
          ? p.plan(choice, password)
          : p.plan(choice, password, parsedTimeout));
        if (!planMatchesChoice(choice, got.way)) {
          api.opDiscard(got.plan.opId).catch(() => {});
          setLine('The Protect plan returned a different way to open than the one chosen.');
          return;
        }
        if (choice === 'everyday') setEverydaySpent(true);
        holdPlan(scope, got.plan.opId);
        setHeld(got);
        setPassword('');
        setRepeat('');
        if (choice === 'everyday' && got.advice?.kind === 'short') {
          setPendingShort(got.advice);
        } else {
          setStep(2);
        }
      } catch (reason) {
        const ui = uiErrorOf(reason);
        if (
          choice === 'everyday' &&
          ui.code === CORE_ERROR_CODES.SECRETS_ACCOUNT_PASSWORD_REFUSED
        ) {
          if (
            ui.fields.reason === 'no_password' &&
            password === '' &&
            p.ways?.emptyEntryFallsBack === true
          ) {
            // B75 (2): empty submission fell back to a separate lock password before checking OS.
            setChoice('lock_password');
            setPassword('');
            setRepeat('');
            setFallbackBanner(EMPTY_ACCOUNT_PASSWORD_FALLBACK_LINE);
            return;
          }
          // B37: any OS-checked everyday refusal spends this dialog run's one check.
          setEverydaySpent(true);
          const wait = waitSecsMs(ui);
          if (wait !== null) startEverydayRetry(wait);
          const ref = authRefusal(ui, true, 'system');
          if (ref.lines.length > 0) setLine(ref.lines.join(' '));
          else showFailure(ui);
          return;
        }
        fail(reason);
      } finally {
        setBusy(false);
      }
      return;
    }
    if (step === 3 && held !== null) {
      setBusy(true);
      const sent = typed;
      setTyped('');
      try {
        await p.confirmKey(held.plan.opId, sent);
      } catch (reason) {
        fail(reason);
        setBusy(false);
        return;
      }
      setStep(4);
      await run(held.plan.opId);
    }
  };

  const back =
    step === 0 || step === 4
      ? undefined
      : () => {
          said();
          if (step === 2 || (step === 1 && pendingShort !== null)) drop();
          setStep(step - 1);
        };

  const showsEverydayChooser = p.ways !== undefined && p.ways.way === 'account_password';
  const everydayBlocked = p.ways?.refused !== null || everydaySpent || everydayRetryIn !== null;
  const fallbackReason =
    p.ways?.way === 'lock_password' && p.ways.fallback !== null
      ? WAY_FALLBACK_LINES[p.ways.fallback]
      : null;
  const warning = choice === 'lock_password' ? shortWarning(password) : null;
  const stepLabels =
    p.ways !== undefined
      ? ([
          PROTECT_STEPS[0],
          HOW_IT_OPENS_TITLE,
          PROTECT_STEPS[2],
          PROTECT_STEPS[3],
          PROTECT_STEPS[4],
        ] as const)
      : PROTECT_STEPS;

  const steps: ReactNode[] = [
    <>
      <p>{protectIntro(p.store)}</p>
      {p.restart && <p data-tone="warn">{RESTART_NOTE}</p>}
      <p>{AGENT_NOTE}</p>
      <p>{AT_REST}</p>
      <div style={{ display: 'flex', flexDirection: 'column', gap: 6, marginTop: 8 }}>
        <span style={{ fontSize: 12, fontWeight: 500, color: 'var(--fg-muted)' }}>
          CLI unlock window (--timeout, minutes)
        </span>
        <div style={{ display: 'flex', flexWrap: 'wrap', gap: 6, alignItems: 'center' }}>
          {[
            { label: 'Default', value: '' },
            { label: '5m', value: '5' },
            { label: '30m', value: '30' },
            { label: '60m', value: '60' },
          ].map((preset) => (
            <Button
              key={preset.label}
              size={26}
              variant={timeoutDraft.trim() === preset.value ? 'primary' : 'secondary'}
              onClick={() => {
                setTimeoutDraft(preset.value);
                said();
              }}
            >
              {preset.label}
            </Button>
          ))}
        </div>
        <TextField
          label="Custom CLI unlock minutes (optional)"
          value={timeoutDraft}
          onChange={(value) => {
            setTimeoutDraft(value);
            said();
          }}
          placeholder="Default (blank)"
          hint="Controls how long `apprafter unlock` stays valid for CLI sessions."
        />
      </div>
    </>,
    <>
      {fallbackReason !== null && <p className="lock-notes">{fallbackReason}</p>}
      {fallbackBanner !== null && <p className="lock-notes">{fallbackBanner}</p>}
      {showsEverydayChooser && (
        <ChoiceCardGroup
          legend={HOW_IT_OPENS_TITLE}
          value={choice}
          columns={2}
          options={[
            {
              value: 'everyday',
              label: ACCOUNT_PASSWORD_WAY_LABEL,
              sub: ACCOUNT_PASSWORD_WAY_SUB,
              disabled: everydayBlocked || pendingShort !== null,
            },
            {
              value: 'lock_password',
              label: LOCK_PASSWORD_WAY_LABEL,
              sub: LOCK_PASSWORD_WAY_SUB,
              disabled: pendingShort !== null,
            },
          ]}
          onChange={(value) => {
            setChoice(value);
            setPassword('');
            setRepeat('');
            said();
          }}
        />
      )}
      {showsEverydayChooser && (p.ways?.refused !== null || everydayRetryIn !== null) && (
        <div className="confirm-refusal" role="alert">
          <p>{BACKOFF_PICK_OTHER_HINT}</p>
          {everydayRetryIn !== null && <p aria-live="off">{retryLine(everydayRetryIn)}</p>}
        </div>
      )}
      {choice === 'everyday' && (
        <>
          {p.ways !== undefined && p.ways.notes.length > 0 && (
            <ul className="lock-slot-notes">
              {p.ways.notes.map((note) => (
                <li key={note.kind}>{SLOT_NOTE_LINES[note.kind]}</li>
              ))}
            </ul>
          )}
          <p className="lock-notes">{ACCOUNT_CHECK_ONCE_NOTE}</p>
          <PasswordField
            label={ACCOUNT_PASSWORD_FIELD}
            value={password}
            onChange={(value) => {
              setPassword(value);
              said();
            }}
            {...(p.ways?.emptyEntryFallsBack && { hint: EMPTY_ACCOUNT_PASSWORD_HINT })}
            mono={false}
            readOnly={busy || pendingShort !== null}
          />
          {pendingShort !== null && pendingShort.kind === 'short' && held !== null && (
            <div className="lock-advice" role="alert">
              <p data-tone="warn">
                {shortAccountPasswordAsk(pendingShort.chars, pendingShort.recommended)}
              </p>
              <div style={{ display: 'flex', flexWrap: 'wrap', gap: 8, marginTop: 8 }}>
                <Button
                  size={28}
                  variant="primary"
                  onClick={() => {
                    setPendingShort(null);
                    setStep(2);
                  }}
                >
                  {ADD_ANYWAY}
                </Button>
                <Button
                  size={28}
                  variant="secondary"
                  onClick={() => {
                    drop();
                    setChoice('lock_password');
                    setPassword('');
                    setRepeat('');
                    said();
                  }}
                >
                  {USE_SEPARATE_LOCK_PASSWORD}
                </Button>
              </div>
            </div>
          )}
        </>
      )}
      {choice === 'lock_password' && (
        <>
          <PasswordField
            label={PASSWORD_FIELD}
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
            label={REPEAT_FIELD}
            value={repeat}
            onChange={(value) => {
              setRepeat(value);
              said();
            }}
            mono={false}
            readOnly={busy}
          />
        </>
      )}
    </>,
    held !== null && (
      <>
        <p>{RECOVERY_BODY}</p>
        {/* A figure, not a <pre>: a <pre> takes no accessible name. Its CSS keeps the line break. */}
        <figure
          className="recovery-key"
          aria-label={RECOVERY_TITLE}
          onCopy={noCopy}
          onCut={noCopy}
          onContextMenu={noCopy}
        >
          {held.recoveryKey}
        </figure>
        <p className="lock-notes">{recoverySlotIdLine(held.recoverySlotId)}</p>
        {saved ? (
          <p>{COPY_GONE}</p>
        ) : (
          <Button
            size={28}
            onClick={() => {
              said();
              p.copyKey(held.plan.opId).then(
                () => toast({ message: COPIED }),
                (reason: unknown) => showFailure(uiErrorOf(reason)),
              );
            }}
          >
            {COPY_LABEL}
          </Button>
        )}
        <p>{noReset(p.store)}</p>
      </>
    ),
    held !== null && (
      <>
        <PasswordField
          label={CONFIRM_FIELD}
          value={typed}
          onChange={(value) => {
            setTyped(value);
            said();
          }}
          readOnly={busy}
        />
        <Button
          size={26}
          variant="ghost"
          onClick={() => {
            said();
            setStep(2);
          }}
        >
          {SHOW_AGAIN}
        </Button>
        <PlanChanges changes={held.plan.changes} />
      </>
    ),
    <div key="run" className="lock-run">
      <p role="status" aria-live="polite">
        {stage === null ? STARTING : `${stage.title}…`}
      </p>
      <Button
        size={28}
        disabled={!busy || !cancellableAt(stage)}
        onClick={() => {
          api.opCancel(opId).catch((e: unknown) => console.error(`op_cancel ${opId} failed:`, e));
        }}
      >
        Cancel
      </Button>
    </div>,
  ];

  return (
    <Wizard
      title={PROTECT_TITLE}
      steps={stepLabels}
      step={step}
      {...(back !== undefined && { onBack: back })}
      nextLabel={
        ['Continue', 'Continue', SAVED_IT, PROTECT_BUTTON, PROTECT_BUTTON][step] ?? 'Continue'
      }
      nextDisabled={
        (step === 1 && (choice === null || pendingShort !== null)) ||
        (step === 3 && typed.trim() === '') ||
        (step === 4 && !busy)
      }
      busy={busy}
      onNext={() => {
        void next();
      }}
      onClose={close}
    >
      {steps[step]}
      {line !== null && (
        <p className="lock-line" role="alert">
          {line}
        </p>
      )}
      {error !== null && <ErrorPanel error={error} />}
    </Wizard>
  );
}
