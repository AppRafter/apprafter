// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The application detail's own log-stream lifetime (WI-1063): one hook owns at most one
// `op_start_app_logs` run at a time, over the canonical operations machinery — `attach` follows
// the owned OpId (the store's replay, then events as they happen; the store keeps the output,
// capped, and nothing here builds a second store of lines), `op_cancel`/`op_discard` are the
// existing calls, and the OpView the panel renders is the store's own view read through
// `useOperation`, carried as its exact self.
//
// Scope: the drill-in's same registration + workload pick owns start and stop. A new ask
// supersedes the previous run (cancel it first, discard it if the store already ended it), a
// Stop cancels the owned id once, and the lifetime's end — the view left (back, section leave,
// a hidden tab), the lock, the scope's end — cancels the owned process and resets the view, so
// no leave shows another selection's (or a past session's) lines. A start that answers after
// its run was dropped is never followed or shown: its cancel is asked once and one discard
// attempt rides beside it. A cancel refused as LOCKED is expected — the lock ended the
// operation itself — and every other cleanup refusal goes to the mandatory sink.
//
// The wire is injected: `start` matches `D6Api['opStartAppLogs']` exactly, the store calls bind
// `ipc/operations.ts`, `errorOf` is the standard rejection conversion, and `onCleanupError` is
// the owner's sink. Nothing here imports the transport itself; the adapter below binds it once.
import { useCallback, useEffect, useRef, useState } from 'react';
import type { Tone } from '../components/tone';
import { IpcError } from '../ipc/api';
import type { AppLogsArgs } from '../ipc/d6-contracts';
import type { AppLogs } from '../ipc/generated/AppLogs';
import { DESKTOP_ERROR_CODES } from '../ipc/generated/errors';
import type { LogsCounts } from '../ipc/generated/LogsCounts';
import type { LogsEnd } from '../ipc/generated/LogsEnd';
import type { NoLogsRead } from '../ipc/generated/NoLogsRead';
import type { OpId } from '../ipc/generated/OpId';
import type { UiError } from '../ipc/generated/UiError';
import type { OpLine, OpView } from '../ipc/operations';
import {
  attach,
  cancel as cancelOp,
  discard as discardOp,
  operationsSnapshot,
  useOperation,
  watchOperations,
} from '../ipc/operations';
import { useScope } from './scope';

/** No operation has this id: what `useOperation` follows while no run goes (as the doctor's). */
const NO_RUN: OpId = -1;

/** One refused cleanup call, as the mandatory sink receives it. */
export interface AppLogsCleanupFailure {
  readonly kind: 'cancel' | 'discard';
  readonly opId: OpId;
  readonly reason: unknown;
}

/**
 * The operation port the hook runs `app logs` through: `start` is exactly the frozen
 * `D6Api['opStartAppLogs']`; `attach`/`cancel`/`discard` are the operations store's own calls;
 * `errorOf` the standard rejection conversion; `onCleanupError` the mandatory sink. The
 * canonical binding is `createAppLogsPort`; tests inject fakes of the same shape.
 */
export interface AppLogsPort {
  readonly start: (args: AppLogsArgs) => Promise<OpId>;
  readonly attach: (opId: OpId) => () => void;
  readonly cancel: (opId: OpId) => Promise<void>;
  readonly discard: (opId: OpId) => Promise<void>;
  readonly errorOf: (reason: unknown) => UiError;
  readonly onCleanupError: (failure: AppLogsCleanupFailure) => void;
}

/** The standard rejection conversion's type, as `api.uiErrorOf` implements it. */
type ErrorOf = (reason: unknown) => UiError;

/**
 * The canonical `AppLogsPort`: `start` passes the frozen wire method through, the store calls
 * bind `ipc/operations.ts` as it is, and the rejection conversion and the cleanup sink are the
 * caller's own tools, unchanged. Constructing it starts nothing and follows nothing.
 */
export function createAppLogsPort(options: {
  readonly start: (args: AppLogsArgs) => Promise<OpId>;
  readonly errorOf: ErrorOf;
  readonly onCleanupError: (failure: AppLogsCleanupFailure) => void;
}): AppLogsPort {
  return {
    start: (args) => options.start(args),
    attach: (opId) => attach(opId),
    cancel: (opId) => cancelOp(opId),
    discard: (opId) => discardOp(opId),
    errorOf: options.errorOf,
    onCleanupError: options.onCleanupError,
  };
}

/** One ask's whole identity: what the wire is told, exactly (`AppLogsArgs`'s facts). */
export interface AppLogsAsk {
  readonly workload: string | null;
  readonly pod: string | null;
  readonly container: string | null;
  /** Lines from the end; `< 0` (the default `-1`) omits the flag — all lines. `0` is valid. */
  readonly tail: number;
  readonly follow: boolean;
}

/** The section's form, as the reader typed it — parsed only when an ask is made. */
export interface AppLogsForm {
  /** The chosen pod, or null for the workload pick's (or registration's) own resolution. */
  readonly pod: string | null;
  /** Empty means `-1`; a non-negative integer is lines from the end; anything else is invalid. */
  readonly tail: string;
  /** Empty means no `--container` flag. */
  readonly container: string;
}

/** The parsed tail: `-1` for all (empty or negative), `0`–n valid, null when not a number. */
export function parseTail(text: string): number | null {
  const t = text.trim();
  if (t === '' || t === '-1') return -1;
  if (!/^-?\d+$/.test(t)) return null;
  const n = Number(t);
  if (!Number.isSafeInteger(n)) return null;
  return n < 0 ? -1 : n;
}

/** The tail, in the ask's own words. */
export const tailWords = (tail: number): string =>
  tail < 0 ? 'all lines' : tail === 0 ? 'no historical lines' : `the last ${tail} lines`;

/** One ask, in one honest line — the identity the wire was given, nothing inferred. */
export const askWords = (ask: AppLogsAsk): string => {
  const parts = ['app logs'];
  if (ask.workload !== null) parts.push(`workload ${ask.workload}`);
  if (ask.pod !== null) parts.push(`pod ${ask.pod}`);
  parts.push(`tail ${tailWords(ask.tail)}`);
  if (ask.container !== null) parts.push(`container ${ask.container}`);
  return parts.join(' · ');
};

export type AppLogsEnd =
  | { readonly kind: 'finished'; readonly facts: AppLogs }
  | { readonly kind: 'cancelled'; readonly byStop: boolean }
  | { readonly kind: 'failed'; readonly error: UiError };

/** What the section shows: idle, a run waiting for its id, a run with one, and its honest end. */
export type AppLogsState =
  | { readonly status: 'idle' }
  | { readonly status: 'starting'; readonly ask: AppLogsAsk }
  | { readonly status: 'running'; readonly ask: AppLogsAsk; readonly opId: OpId }
  | {
      readonly status: 'ended';
      readonly ask: AppLogsAsk;
      /** Null when the start itself was refused: no operation ever existed. */
      readonly opId: OpId | null;
      readonly end: AppLogsEnd;
    };

// --- The typed answer's decoder: shape validation over the finished outcome's result, so a
// wrong shape is an honest failed end and never dressed up as facts. Returns the exact input
// object on success (no clone, no rebuild), null on any wrong shape.

const isRecord = (value: unknown): value is Record<string, unknown> =>
  typeof value === 'object' && value !== null && !Array.isArray(value);

const isString = (value: unknown): value is string => typeof value === 'string';

const isStringArray = (value: unknown): value is string[] =>
  Array.isArray(value) && value.every((entry) => typeof entry === 'string');

const isFiniteNumber = (value: unknown): value is number =>
  typeof value === 'number' && Number.isFinite(value);

const isLogsCounts = (value: unknown): value is LogsCounts =>
  isRecord(value) &&
  isFiniteNumber(value.stdoutEvents) &&
  isFiniteNumber(value.stderrEvents) &&
  isFiniteNumber(value.stdoutBytes) &&
  isFiniteNumber(value.stderrBytes);

const isLogsEnd = (value: unknown): value is LogsEnd => {
  if (!isRecord(value)) return false;
  if (value.end === 'exited') {
    const { exit } = value;
    return (exit === null || isFiniteNumber(exit)) && isLogsCounts(value.counts);
  }
  return value.end === 'stopped' && isLogsCounts(value.counts);
};

const isNoLogsRead = (value: unknown): value is NoLogsRead => {
  if (!isRecord(value)) return false;
  switch (value.why) {
    case 'missing':
    case 'no_destination_namespace':
      return true;
    case 'unknown_workload':
      return isString(value.asked) && isStringArray(value.available);
    case 'unplaceable':
      return isString(value.name);
    case 'invalid_identity':
      return (
        (value.name === null || isString(value.name)) &&
        (value.namespace === null || isString(value.namespace))
      );
    default:
      return false;
  }
};

/** Decode a finished `app logs` outcome's result: the exact object, or null on a wrong shape. */
export function decodeAppLogs(value: unknown): AppLogs | null {
  if (!isRecord(value)) return null;
  if (value.logs === 'refused') {
    return isNoLogsRead(value.why) ? { logs: 'refused', why: value.why } : null;
  }
  if (value.logs === 'ran') {
    const { namespace, workloads, end } = value;
    return isString(namespace) && isStringArray(workloads) && isLogsEnd(end)
      ? { logs: 'ran', namespace, workloads, end }
      : null;
  }
  return null;
}

// --- The typed answer's own words: each arm said its own way, nothing reclassified.

/** Why no log stream was launched, as the typed `refused` answer says it. */
export function noLogsReadWords(why: NoLogsRead): string {
  switch (why.why) {
    case 'missing':
      return 'The cluster was reached, but nothing answers for this registration: no log stream was started.';
    case 'no_destination_namespace':
      return 'This registration has no destination namespace to point the log read at, so nothing was streamed.';
    case 'unknown_workload':
      return `No workload named “${why.asked}” is among this registration’s workloads${
        why.available.length > 0
          ? ` (it deploys ${why.available.join(', ')})`
          : ' (it deploys none)'
      }, so nothing was streamed.`;
    case 'unplaceable':
      return `Workload “${why.name}” has no resolvable namespace, so no pod could be picked and nothing was streamed.`;
    case 'invalid_identity':
      if (why.name !== null) {
        return `The name “${why.name}” (namespace ${why.namespace ?? 'unknown'}) failed its identity check, so nothing was streamed.`;
      }
      if (why.namespace !== null) {
        return `The namespace ${why.namespace} failed its identity check, so nothing was streamed.`;
      }
      return 'The identity failed its check, so nothing was streamed.';
    default: {
      const rest: never = why;
      return rest;
    }
  }
}

/** How the `kubectl logs` child itself ended, as the typed answer says it. */
export function logsEndWords(end: LogsEnd): string {
  if (end.end === 'stopped') return 'The log command was stopped.';
  if (end.exit === null) return 'The log command was ended by a signal.';
  return `The log command exited ${end.exit}.`;
}

/** The end banner's words, from the run's own terminal — nothing invented between the arms. */
export function appLogsOutcomeWords(end: AppLogsEnd): {
  readonly title: string;
  readonly text: string;
  readonly tone: Tone;
} {
  switch (end.kind) {
    case 'finished': {
      const { facts } = end;
      if (facts.logs === 'refused') {
        return {
          title: 'No log stream was started',
          text: noLogsReadWords(facts.why),
          tone: 'neutral',
        };
      }
      const counts = facts.end.counts;
      if (counts.stdoutEvents === 0 && counts.stderrEvents === 0) {
        return {
          title: 'The log read finished',
          text: 'The read finished with no output in this window.',
          tone: 'ok',
        };
      }
      return {
        title: 'The log read finished',
        text: `${logsEndWords(facts.end)} The output above is what this read streamed.`,
        tone: facts.end.end === 'exited' && facts.end.exit === 0 ? 'ok' : 'warn',
      };
    }
    case 'cancelled':
      return end.byStop
        ? { title: 'Stopped', text: 'The log stream ended when you pressed Stop.', tone: 'neutral' }
        : {
            title: 'Cancelled',
            text: 'The log stream was cancelled — the view was left, or the session locked.',
            tone: 'neutral',
          };
    case 'failed':
      return {
        title: 'The log read failed',
        text:
          end.error.help === null ? end.error.message : `${end.error.message} ${end.error.help}`,
        tone: 'err',
      };
  }
}

// --- One run's bookkeeping, captured per closure so no callback can touch another run.

interface Run {
  readonly ask: AppLogsAsk;
  /** The operation's id once `start` answered; null while it waits. */
  opId: OpId | null;
  /** Superseded, or the view's lifetime ended: its answers go nowhere. */
  dropped: boolean;
  /** The store showed its end (or the start was refused): nothing left to cancel. */
  ended: boolean;
  /** A cancel was asked once; cancellations are requests, so never a second one. */
  cancelRequested: boolean;
  /** Stops the end watcher; set once the id is known. */
  unwatch: (() => void) | null;
}

const isLockedRefusal = (reason: unknown): boolean =>
  reason instanceof IpcError && reason.error.code === DESKTOP_ERROR_CODES.LOCKED;

/** The fixed answer for a finished outcome whose result failed the shape validation. */
const INVALID_ANSWER: UiError = {
  code: null,
  message: 'The log read answered an invalid result.',
  help: null,
  causes: [],
  fields: {},
};

/**
 * The application detail's Logs section state. The ask carries its exact identity; the store's
 * own view of the owned id is what the panel renders (`view.lines` is the store's array, never
 * a copy). `ask(follow, pod?)` supersedes any current run; `stop` cancels the owned id once.
 */
export function useAppLogs(options: {
  /** The target the drill-in names — part of every ask's identity. */
  readonly target: string;
  readonly registration: string;
  /**
   * The detail's workload pick — part of every ask and of the run's scope: changing it ends
   * the current run (cancel/discard as the facts go) and resets the view, so one pick's lines
   * are never shown under another's.
   */
  readonly workload: string | null;
  readonly port: AppLogsPort;
}): {
  readonly state: AppLogsState;
  /** The store's own view of the owned id; undefined while none is followed. */
  readonly view: OpView | undefined;
  readonly form: AppLogsForm;
  readonly setForm: (next: AppLogsForm) => void;
  /** False while the tail text is not a number the wire accepts: asks stay disabled. */
  readonly tailOpen: boolean;
  readonly stopOpen: boolean;
  readonly ask: (follow: boolean, pod?: string) => void;
  readonly stop: () => void;
} {
  const { target, registration, workload, port } = options;
  const scope = useScope();
  const [state, setState] = useState<AppLogsState>({ status: 'idle' });
  const [form, setFormState] = useState<AppLogsForm>({ pod: null, tail: '', container: '' });
  const formRef = useRef(form);
  const runRef = useRef<Run | null>(null);

  const setForm = useCallback((next: AppLogsForm) => {
    formRef.current = next;
    setFormState(next);
  }, []);

  /** Ask the operation's cancel once; a lock already ended it, another refusal is the sink's. */
  const requestCancel = useCallback(
    (run: Run): void => {
      const opId = run.opId;
      if (run.cancelRequested || opId === null) return;
      run.cancelRequested = true;
      port.cancel(opId).catch((reason: unknown) => {
        if (isLockedRefusal(reason)) return;
        port.onCleanupError({ kind: 'cancel', opId, reason });
      });
    },
    [port],
  );

  /** Forget an ended operation once; a refusal is the sink's fact alone. */
  const requestDiscard = useCallback(
    (run: Run): void => {
      const opId = run.opId;
      if (opId === null || !run.ended) return;
      port.discard(opId).catch((reason: unknown) => {
        port.onCleanupError({ kind: 'discard', opId, reason });
      });
    },
    [port],
  );

  /** Retire a run: stop its watcher, mark it dropped, then cancel-or-discard as the facts go. */
  const retire = useCallback(
    (run: Run): void => {
      run.dropped = true;
      run.unwatch?.();
      run.unwatch = null;
      if (run.ended) requestDiscard(run);
      else requestCancel(run);
    },
    [requestCancel, requestDiscard],
  );

  /** The run's own end: its watcher goes, the terminal is said, and a dropped run says nothing. */
  const endRun = useCallback((run: Run, opId: OpId, end: AppLogsEnd): void => {
    run.unwatch?.();
    run.unwatch = null;
    run.ended = true;
    if (run.dropped) return;
    setState({ status: 'ended', ask: run.ask, opId, end });
  }, []);

  const ask = useCallback(
    (follow: boolean, pod?: string): void => {
      if (scope.gone()) return;
      const tail = parseTail(formRef.current.tail);
      if (tail === null) return;
      const chosen = (pod !== undefined ? pod : formRef.current.pod) ?? '';
      const podName = chosen.trim() === '' ? null : chosen.trim();
      const container = formRef.current.container.trim();
      const askAsk: AppLogsAsk = {
        workload,
        pod: podName,
        container: container === '' ? null : container,
        tail,
        follow,
      };
      const previous = runRef.current;
      if (previous !== null) retire(previous);
      const run: Run = {
        ask: askAsk,
        opId: null,
        dropped: false,
        ended: false,
        cancelRequested: false,
        unwatch: null,
      };
      runRef.current = run;
      setState({ status: 'starting', ask: askAsk });
      const watchRun = (): void => {
        // The run's own end and follow break, watched on the store until the terminal or a leave.
        const opId = run.opId;
        if (opId === null) return;
        let off: () => void = () => {};
        const check = (): void => {
          const view = operationsSnapshot().get(opId);
          if (view === undefined) return;
          const end = view.end;
          if (end !== null) {
            const byStop = run.cancelRequested;
            if (end.state === 'failed') {
              endRun(run, opId, { kind: 'failed', error: end.error });
            } else if (end.outcome.status === 'cancelled') {
              endRun(run, opId, { kind: 'cancelled', byStop });
            } else {
              const facts = decodeAppLogs(end.outcome.result);
              endRun(
                run,
                opId,
                facts === null
                  ? { kind: 'failed', error: INVALID_ANSWER }
                  : { kind: 'finished', facts },
              );
            }
          } else if (view.attachError !== null && !run.ended) {
            // The local following broke; the operation may still run: say the failure with the
            // store's own error, and ask the cancel once.
            run.unwatch?.();
            run.unwatch = null;
            requestCancel(run);
            if (!run.dropped) {
              setState({
                status: 'ended',
                ask: run.ask,
                opId,
                end: { kind: 'failed', error: view.attachError },
              });
            }
          }
        };
        off = watchOperations(check);
        run.unwatch = () => off();
        check();
      };
      void (async (): Promise<void> => {
        let opId: OpId;
        try {
          opId = await port.start({
            target,
            registration,
            workload: run.ask.workload,
            pod: run.ask.pod,
            follow: run.ask.follow,
            tail: run.ask.tail,
            container: run.ask.container,
          });
        } catch (reason) {
          if (run.dropped) return; // The leave/supersede came first: a late refusal goes nowhere.
          run.ended = true;
          setState({
            status: 'ended',
            ask: run.ask,
            opId: null,
            end: { kind: 'failed', error: port.errorOf(reason) },
          });
          return;
        }
        if (run.dropped) {
          // The late id is never followed or shown; its cancel is asked once, and one discard
          // attempt rides beside it (the store may not have ended it yet — a cancel is a request).
          const late: Run = { ...run, opId };
          requestCancel(late);
          port.discard(opId).catch((reason: unknown) => {
            port.onCleanupError({ kind: 'discard', opId, reason });
          });
          return;
        }
        run.opId = opId;
        setState({ status: 'running', ask: run.ask, opId });
        watchRun();
      })();
    },
    [scope, port, target, registration, workload, retire, requestCancel, endRun],
  );

  const stop = useCallback((): void => {
    const run = runRef.current;
    if (run === null || run.dropped || run.ended) return;
    requestCancel(run);
  }, [requestCancel]);

  // The pick is part of the run's scope: another pick ends the run and resets the view, so one
  // pick's lines are never shown under another's.
  const pickRef = useRef(workload);
  useEffect(() => {
    if (pickRef.current === workload) return;
    pickRef.current = workload;
    const run = runRef.current;
    runRef.current = null;
    if (run !== null) retire(run);
    setState({ status: 'idle' });
  }, [workload, retire]);

  // The view's end (back, section leave, a hidden tab) and the scope's end (the lock, the tab's
  // end) both close the section's lifetime: the owned process is cancelled — an ended one
  // discarded — and the view resets, so no leave shows another session's lines. Activity keeps
  // a hidden tab mounted but unmounts its effects, so this one effect is the whole leave.
  useEffect(() => {
    const offGone = scope.onGone(() => {
      const run = runRef.current;
      runRef.current = null;
      if (run !== null) retire(run);
    });
    return () => {
      offGone();
      const run = runRef.current;
      runRef.current = null;
      if (run !== null) retire(run);
      setState({ status: 'idle' });
    };
  }, [scope, retire]);

  const followedId = state.status === 'running' || state.status === 'ended' ? state.opId : null;
  // The follower: the store's ONE subscription for this id — its replay, then events as they
  // happen (useOperation only reads; without this nothing streams). Held while the run is
  // shown, its end included, so the output stays readable after it finishes; released when the
  // id changes or the view's effects end — the same leaves that retire the run above.
  useEffect(() => {
    if (followedId === null) return;
    return port.attach(followedId);
  }, [followedId, port]);
  const view = useOperation(followedId ?? NO_RUN);

  return {
    state,
    view,
    form,
    setForm,
    tailOpen: parseTail(form.tail) !== null,
    stopOpen: state.status === 'running',
    ask,
    stop,
  };
}

/** The stream label one output line carries; a dropped count's line says its own fact. */
export const streamLabel = (line: OpLine): string | null => {
  switch (line.kind) {
    case 'stdout':
    case 'stderr':
    case 'warning':
    case 'notice':
      return line.kind;
    default:
      return null;
  }
};
