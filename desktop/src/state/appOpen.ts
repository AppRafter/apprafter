// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The application detail's own forward lifetime (WI-1068): one hook owns at most one
// `op_start_app_open` run at a time, over the canonical operations machinery — `attach`
// follows the owned OpId (the store's replay, then events as they happen), `op_cancel` /
// `op_discard` are the existing calls, and the OpView the panel renders is the store's own
// view read through `useOperation`, carried as its exact self. The ONE actionable readiness
// fact is the store's typed `ready` (OpenReady): the numeric loopback port the child
// actually bound, plus the Service it hangs off — the hook builds the one canonical
// `http://localhost:<port>` address from it and shows it only while THIS run is running,
// is not being stopped, and still carries the fact. A terminal event clears it (the store
// does), a stop hides it at once (the hook's own flag), and no URL ever crosses IPC.
//
// Scope: the drill-in's same registration + workload pick owns start and stop. A new ask
// supersedes the previous run (cancel it first, discard it if the store already ended it),
// Stop cancels the owned id once (also while the id is still being answered: the stop is a
// request the run completes the moment its id arrives), and the lifetime's end — the view
// left (back, section leave, a hidden tab), the lock, the pick's change — cancels the owned
// process and resets the view, so no leave shows another selection's address. A start that
// answers after its run was dropped is never followed or shown: its cancel is asked once
// and one discard attempt rides beside it. A cancel refused as LOCKED is expected — the
// lock ended the operation itself — and every other cleanup refusal goes to the mandatory
// sink.
//
// The unhealthy refusal is the typed `refused`/`unhealthy` answer with the FRESH sync and
// health the command observed: the section shows exactly that pair and offers Continue,
// which re-asks THIS selection (the pick's change retires the run, so no stale refusal can
// fire) with the shown pair as the ack — the command re-checks it against its own fresh
// read and refuses again with the new facts if the cluster moved on. No ack is invented
// here, ever.
//
// The wire is injected: `start` matches `D6Api['opStartAppOpen']` exactly, the store calls
// bind `ipc/operations.ts`, `errorOf` is the standard rejection conversion, and
// `onCleanupError` is the owner's sink. Nothing here imports the transport itself; the
// adapter below binds it once.
import { useCallback, useEffect, useRef, useState } from 'react';
import type { Tone } from '../components/tone';
import { IpcError } from '../ipc/api';
import type { AppOpenArgs } from '../ipc/d6-contracts';
import type { AppOpen } from '../ipc/generated/AppOpen';
import { DESKTOP_ERROR_CODES } from '../ipc/generated/errors';
import type { ForwardEnd } from '../ipc/generated/ForwardEnd';
import type { LogsCounts } from '../ipc/generated/LogsCounts';
import type { NoOpenRead } from '../ipc/generated/NoOpenRead';
import type { OpenReady } from '../ipc/generated/OpenReady';
import type { OpId } from '../ipc/generated/OpId';
import type { ServiceInfo } from '../ipc/generated/ServiceInfo';
import type { UiError } from '../ipc/generated/UiError';
import type { UnhealthyAck } from '../ipc/generated/UnhealthyAck';
import type { OpView } from '../ipc/operations';
import {
  attach,
  cancel as cancelOp,
  discard as discardOp,
  operationsSnapshot,
  useOperation,
  watchOperations,
} from '../ipc/operations';
import { useScope } from './scope';

/** No operation has this id: what `useOperation` follows while no run goes (as the logs'). */
const NO_RUN: OpId = -1;

/** One refused cleanup call, as the mandatory sink receives it. */
export interface AppOpenCleanupFailure {
  readonly kind: 'cancel' | 'discard';
  readonly opId: OpId;
  readonly reason: unknown;
}

/**
 * The operation port the hook runs `app open` through: `start` is exactly the frozen
 * `D6Api['opStartAppOpen']`; `attach`/`cancel`/`discard` are the operations store's own
 * calls; `errorOf` the standard rejection conversion; `onCleanupError` the mandatory sink.
 * The canonical binding is `createAppOpenPort`; tests inject fakes of the same shape.
 */
export interface AppOpenPort {
  readonly start: (args: AppOpenArgs) => Promise<OpId>;
  readonly attach: (opId: OpId) => () => void;
  readonly cancel: (opId: OpId) => Promise<void>;
  readonly discard: (opId: OpId) => Promise<void>;
  readonly errorOf: (reason: unknown) => UiError;
  readonly onCleanupError: (failure: AppOpenCleanupFailure) => void;
}

/** The standard rejection conversion's type, as `api.uiErrorOf` implements it. */
type ErrorOf = (reason: unknown) => UiError;

/**
 * The canonical `AppOpenPort`: `start` passes the frozen wire method through, the store
 * calls bind `ipc/operations.ts` as it is, and the rejection conversion and the cleanup
 * sink are the caller's own tools, unchanged. Constructing it starts nothing and follows
 * nothing.
 */
export function createAppOpenPort(options: {
  readonly start: (args: AppOpenArgs) => Promise<OpId>;
  readonly errorOf: ErrorOf;
  readonly onCleanupError: (failure: AppOpenCleanupFailure) => void;
}): AppOpenPort {
  return {
    start: (args) => options.start(args),
    attach: (opId) => attach(opId),
    cancel: (opId) => cancelOp(opId),
    discard: (opId) => discardOp(opId),
    errorOf: options.errorOf,
    onCleanupError: options.onCleanupError,
  };
}

/** One ask's whole identity: what the wire is told, exactly (`AppOpenArgs`'s facts). */
export interface AppOpenAsk {
  readonly workload: string | null;
  /** The Service (remote) port override; null is the Service's first declared port. */
  readonly containerPort: number | null;
  /** The loopback port override; null is the command's own default and probe. */
  readonly localPort: number | null;
  /** True asks the native side to open exactly the ready address in the browser, once. */
  readonly openBrowser: boolean;
}

/** The section's form, as the reader typed it — parsed only when an ask is made. */
export interface AppOpenForm {
  /** Empty means no Service-port override (the Service's first declared port). */
  readonly containerPort: string;
  /** Empty means no local-port override (the command's own default and probe). */
  readonly localPort: string;
}

/** One port field's parse: blank is the default, a whole number in 1..65535 is a port. */
export type ParsedPort =
  | { readonly kind: 'default' }
  | { readonly kind: 'port'; readonly port: number }
  | { readonly kind: 'invalid' };

export function parsePort(text: string): ParsedPort {
  const t = text.trim();
  if (t === '') return { kind: 'default' };
  if (!/^\d+$/.test(t)) return { kind: 'invalid' };
  const n = Number(t);
  if (!Number.isSafeInteger(n) || n < 1 || n > 65535) return { kind: 'invalid' };
  return { kind: 'port', port: n };
}

/** The form's two ports, as the wire carries them — and whether the ask may go at all. */
export const portsOfForm = (
  form: AppOpenForm,
): {
  readonly containerPort: number | null;
  readonly localPort: number | null;
  readonly open: boolean;
} => {
  const containerPort = parsePort(form.containerPort);
  const localPort = parsePort(form.localPort);
  const open = containerPort.kind !== 'invalid' && localPort.kind !== 'invalid';
  return {
    containerPort: containerPort.kind === 'port' ? containerPort.port : null,
    localPort: localPort.kind === 'port' ? localPort.port : null,
    open,
  };
};

/** One ask, in one honest line — the identity the wire was given, nothing inferred. */
export const askWords = (ask: AppOpenAsk): string => {
  const parts = ['app open'];
  if (ask.workload !== null) parts.push(`workload ${ask.workload}`);
  if (ask.containerPort !== null) parts.push(`service port ${ask.containerPort}`);
  if (ask.localPort !== null) parts.push(`local port ${ask.localPort}`);
  parts.push(ask.openBrowser ? 'open browser when ready' : 'forward only');
  return parts.join(' · ');
};

export type AppOpenEnd =
  | { readonly kind: 'finished'; readonly facts: AppOpen }
  | { readonly kind: 'cancelled'; readonly byStop: boolean }
  | { readonly kind: 'failed'; readonly error: UiError };

/** The typed unhealthy refusal: the observed sync/health pair a Continue must send back. */
export type UnhealthyRefusal = Extract<NoOpenRead, { why: 'unhealthy' }>;

/** What the section shows: idle, a run waiting for its id, a run with one, and its honest end. */
export type AppOpenState =
  | { readonly status: 'idle' }
  | { readonly status: 'starting'; readonly ask: AppOpenAsk }
  | { readonly status: 'running'; readonly ask: AppOpenAsk; readonly opId: OpId }
  | {
      readonly status: 'ended';
      readonly ask: AppOpenAsk;
      /** Null when the start itself was refused: no operation ever existed. */
      readonly opId: OpId | null;
      readonly end: AppOpenEnd;
    };

// --- The typed answer's decoder: shape validation over the finished outcome's result, so a
// wrong shape is an honest failed end and never dressed up as facts. Returns the exact input
// object on success (no clone, no rebuild), null on any wrong shape.

const isRecord = (value: unknown): value is Record<string, unknown> =>
  typeof value === 'object' && value !== null && !Array.isArray(value);

const isString = (value: unknown): value is string => typeof value === 'string';

const isStringArray = (value: unknown): value is string[] =>
  Array.isArray(value) && value.every((entry) => typeof entry === 'string');

const isStringOrNull = (value: unknown): value is string | null =>
  value === null || isString(value);

const isFiniteNumber = (value: unknown): value is number =>
  typeof value === 'number' && Number.isFinite(value);

const isCounts = (value: unknown): value is LogsCounts =>
  isRecord(value) &&
  isFiniteNumber(value.stdoutEvents) &&
  isFiniteNumber(value.stderrEvents) &&
  isFiniteNumber(value.stdoutBytes) &&
  isFiniteNumber(value.stderrBytes);

const isServiceInfo = (value: unknown): value is ServiceInfo =>
  isRecord(value) &&
  isString(value.name) &&
  isStringArray(value.ports) &&
  value.ports.every(isFiniteNumber);

const isForwardEnd = (value: unknown): value is ForwardEnd => {
  if (!isRecord(value)) return false;
  if (value.end === 'exited' || value.end === 'failed') {
    return (value.exit === null || isFiniteNumber(value.exit)) && isCounts(value.counts);
  }
  return (value.end === 'stopped' || value.end === 'not_ready') && isCounts(value.counts);
};

const isResolution = (
  value: unknown,
): value is Extract<AppOpen, { open: 'resolved' }>['resolution'] =>
  isRecord(value) &&
  isString(value.namespace) &&
  isString(value.workload) &&
  isServiceInfo(value.service) &&
  isFiniteNumber(value.containerPort) &&
  isStringOrNull(value.sync) &&
  isStringOrNull(value.health);

const isNoOpenRead = (value: unknown): value is NoOpenRead => {
  if (!isRecord(value)) return false;
  switch (value.why) {
    case 'missing':
    case 'no_destination_namespace':
    case 'no_workloads':
    case 'no_service_match':
    case 'local_port_zero':
      return true;
    case 'unhealthy':
      return isStringOrNull(value.sync) && isStringOrNull(value.health);
    case 'choose_workload':
    case 'unknown_workload':
      return (
        isStringArray(value.available) && (value.why === 'choose_workload' || isString(value.asked))
      );
    case 'ambiguous_service':
      return Array.isArray(value.candidates) && value.candidates.every(isServiceInfo);
    case 'no_service_port':
      return isString(value.service);
    case 'invalid_identity':
      return isStringOrNull(value.name) && isStringOrNull(value.namespace);
    case 'no_free_local_port':
      return isFiniteNumber(value.start) && isFiniteNumber(value.tried);
    default:
      return false;
  }
};

/** Decode a finished `app open` outcome's result: the exact object, or null on a wrong shape. */
export function decodeAppOpen(value: unknown): AppOpen | null {
  if (!isRecord(value)) return null;
  if (value.open === 'refused')
    return isNoOpenRead(value.why) ? { open: 'refused', why: value.why } : null;
  if (value.open === 'resolved') {
    return isResolution(value.resolution)
      ? { open: 'resolved', resolution: value.resolution }
      : null;
  }
  if (value.open === 'forwarded') {
    return isResolution(value.resolution) &&
      isFiniteNumber(value.localPort) &&
      isForwardEnd(value.end)
      ? {
          open: 'forwarded',
          resolution: value.resolution,
          localPort: value.localPort,
          end: value.end,
        }
      : null;
  }
  return null;
}

// --- The typed answer's own words: each arm said its own way, nothing reclassified.

/** The observed verdicts, in the CLI's own words — an absent one is Unknown, never invented. */
export const syncHealthWords = (sync: string | null, health: string | null): string =>
  `sync ${sync ?? 'Unknown'}, health ${health ?? 'Unknown'}`;

/** Why no forward was launched, as the typed `refused` answer says it. */
export function noOpenReadWords(why: NoOpenRead): {
  readonly title: string;
  readonly text: string;
  readonly tone: Tone;
} {
  switch (why.why) {
    case 'missing':
      return {
        title: 'Nothing to open',
        text: 'The cluster was reached, but nothing answers for this registration: no forward was started.',
        tone: 'neutral',
      };
    case 'no_destination_namespace':
      return {
        title: 'Nothing to open',
        text: 'This registration has no destination namespace to point a forward at, so none was started.',
        tone: 'neutral',
      };
    case 'unhealthy':
      return {
        title: 'This registration is not Healthy',
        text: `The cluster reports ${syncHealthWords(why.sync, why.health)} right now. Continuing is your call: the forward re-checks these facts against the cluster's own fresh read before it starts.`,
        tone: 'warn',
      };
    case 'choose_workload':
      return {
        title: 'Choose a workload first',
        text: `This registration deploys ${why.available.length} workloads (${why.available.join(', ')}), and each has its own Service. Pick a workload above, then ask again — nothing was guessed.`,
        tone: 'neutral',
      };
    case 'unknown_workload':
      return {
        title: 'The picked workload is not this registration’s',
        text: `No workload named “${why.asked}” is among this registration's workloads (it deploys: ${why.available.join(', ')}), so nothing was forwarded.`,
        tone: 'err',
      };
    case 'no_workloads':
      return {
        title: 'The primary Service is unknown',
        text: 'This registration reports no AppRafter workload yet — the workload CR has not synced, or the manifest renders raw Kubernetes resources (Deployments and Services directly) — so the Open cannot tell which Service is primary, and none is guessed: no forward was started.',
        tone: 'neutral',
      };
    case 'no_service_match':
      return {
        title: 'No Service to forward',
        text: 'The workload’s labels matched no Service where it lives, so no forward was started. The valid causes: the operator has not rendered the workload’s Service yet (check status again shortly); the workload’s manifest omits its spec.expose block, so no Service is rendered at all and a forward has no target; or the manifest overrides the labels, so the rendered Service no longer carries the selector this section lists by.',
        tone: 'warn',
      };
    case 'ambiguous_service':
      return {
        title: 'More than one Service matches',
        text: `The workload's labels matched ${why.candidates.length} Services (${why.candidates
          .map((service) => `svc/${service.name}`)
          .join(', ')}), and no single one was picked. Nothing was forwarded.`,
        tone: 'warn',
      };
    case 'no_service_port':
      return {
        title: `Service “${why.service}” declares no ports`,
        text: 'The matched Service declares no ports, so there is nothing to point a forward at — unless you override the service port above, nothing was forwarded.',
        tone: 'warn',
      };
    case 'invalid_identity':
      if (why.name !== null) {
        return {
          title: 'The identity failed its check',
          text: `The workload name “${why.name}” failed its identity check, so nothing was forwarded.`,
          tone: 'err',
        };
      }
      if (why.namespace !== null) {
        return {
          title: 'The identity failed its check',
          text: `The namespace ${why.namespace} failed its identity check, so nothing was forwarded.`,
          tone: 'err',
        };
      }
      return {
        title: 'The identity failed its check',
        text: 'The workload identity failed its check, so nothing was forwarded.',
        tone: 'err',
      };
    case 'local_port_zero':
      return {
        title: 'Port 0 is not a local port',
        text: 'The local port override was 0, and there is no honest localhost:0 address. Nothing was forwarded.',
        tone: 'err',
      };
    case 'no_free_local_port':
      return {
        title: 'No free local port was found',
        text: `The local port probe started at ${why.start} and tried ${why.tried} candidates; every one was taken. Nothing was forwarded.`,
        tone: 'warn',
      };
    default: {
      const rest: never = why;
      return rest;
    }
  }
}

/** How the `kubectl port-forward` child itself ended, as the typed answer says it. */
export function forwardEndWords(end: ForwardEnd): string {
  if (end.end === 'stopped') return 'The forward command was stopped.';
  if (end.end === 'not_ready')
    return 'The forward command ended before it reported a loopback listener.';
  if (end.exit === null) return 'The forward command was ended by a signal.';
  return `The forward command exited ${end.exit}.`;
}

/** The end banner's words, from the run's own terminal — nothing invented between the arms. */
export function appOpenOutcomeWords(end: AppOpenEnd): {
  readonly title: string;
  readonly text: string;
  readonly tone: Tone;
} {
  switch (end.kind) {
    case 'finished': {
      const { facts } = end;
      if (facts.open === 'refused') return noOpenReadWords(facts.why);
      if (facts.open === 'resolved') {
        return {
          title: 'Resolved, not forwarded',
          text: `The resolution was read — svc/${facts.resolution.service.name} in namespace ${facts.resolution.namespace}, service port ${facts.resolution.containerPort} — but no forward was launched from this ask.`,
          tone: 'neutral',
        };
      }
      if (facts.end.end === 'failed') {
        return {
          title: 'The forward failed',
          text: `${forwardEndWords(facts.end)} The address is no longer served.`,
          tone: 'err',
        };
      }
      if (facts.end.end === 'not_ready') {
        return {
          title: 'The forward never became ready',
          text: `${forwardEndWords(facts.end)} No address was ever served, and none is claimed.`,
          tone: 'warn',
        };
      }
      return {
        title: 'The forward closed',
        text: `${forwardEndWords(facts.end)} The address is no longer served.`,
        tone: 'neutral',
      };
    }
    case 'cancelled':
      return end.byStop
        ? { title: 'Stopped', text: 'The forward ended when you pressed Stop.', tone: 'neutral' }
        : {
            title: 'Cancelled',
            text: 'The forward was cancelled — the view was left, or the session locked.',
            tone: 'neutral',
          };
    case 'failed':
      return {
        title: 'The forward failed',
        text:
          end.error.help === null ? end.error.message : `${end.error.message} ${end.error.help}`,
        tone: 'err',
      };
  }
}

// --- One run's bookkeeping, captured per closure so no callback can touch another run.

interface Run {
  readonly ask: AppOpenAsk;
  /** The operation's id once `start` answered; null while it waits. */
  opId: OpId | null;
  /** Superseded, or the view's lifetime ended: its answers go nowhere. */
  dropped: boolean;
  /** The store showed its end (or the start was refused): nothing left to cancel. */
  ended: boolean;
  /** A cancel was asked once; cancellations are requests, so never a second one. */
  cancelRequested: boolean;
  /** Stop was pressed while the run went — the address hides at once, whatever the store says. */
  stopRequested: boolean;
  /** Stops the end watcher; set once the id is known. */
  unwatch: (() => void) | null;
}

const isLockedRefusal = (reason: unknown): boolean =>
  reason instanceof IpcError && reason.error.code === DESKTOP_ERROR_CODES.LOCKED;

/** The fixed answer for a finished outcome whose result failed the shape validation. */
const INVALID_ANSWER: UiError = {
  code: null,
  message: 'The open command answered an invalid result.',
  help: null,
  causes: [],
  fields: {},
};

/**
 * The application detail's Open section state. The ask carries its exact identity; the
 * store's own view of the owned id is what the panel renders. `ask(openBrowser, ack?)`
 * supersedes any current run; `stop` cancels the owned id once (also while it is still
 * being answered); `continueAnyway` re-asks the shown unhealthy refusal's exact facts for
 * this same selection.
 */
export function useAppOpen(options: {
  /** The target the drill-in names — part of every ask's identity. */
  readonly target: string;
  readonly registration: string;
  /**
   * The detail's workload pick — part of every ask and of the run's scope: changing it ends
   * the current run and resets the view, so one pick's address is never shown under
   * another's, and a stale unhealthy refusal can never fire for a new pick.
   */
  readonly workload: string | null;
  readonly port: AppOpenPort;
}): {
  readonly state: AppOpenState;
  /** The store's own view of the owned id; undefined while none is followed. */
  readonly view: OpView | undefined;
  readonly form: AppOpenForm;
  readonly setForm: (next: AppOpenForm) => void;
  /** False while either port text is not a blank or a 1..65535 whole number. */
  readonly portsOpen: boolean;
  /** Stop enabled: a run with or without its answered id is going. */
  readonly stopOpen: boolean;
  /** True from the Stop press until the terminal: the address is already gone. */
  readonly stopping: boolean;
  /**
   * The typed readiness fact of THIS run, only while it runs and is not being stopped —
   * the one source of the address, never stdout, never an arbitrary URL.
   */
  readonly ready: OpenReady | null;
  /** The one canonical address the ready fact builds; null hides it, wherever it showed. */
  readonly readyUrl: string | null;
  /** The shown end's unhealthy refusal facts, when that is what the run ended with. */
  readonly unhealthyEnd: UnhealthyRefusal | null;
  readonly ask: (openBrowser: boolean, ack?: UnhealthyAck) => void;
  readonly stop: () => void;
  readonly continueAnyway: () => void;
} {
  const { target, registration, workload, port } = options;
  const scope = useScope();
  const [state, setState] = useState<AppOpenState>({ status: 'idle' });
  const [form, setFormState] = useState<AppOpenForm>({ containerPort: '', localPort: '' });
  const [stopping, setStopping] = useState(false);
  const formRef = useRef(form);
  const runRef = useRef<Run | null>(null);

  const setForm = useCallback((next: AppOpenForm) => {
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
  const endRun = useCallback((run: Run, opId: OpId, end: AppOpenEnd): void => {
    run.unwatch?.();
    run.unwatch = null;
    run.ended = true;
    setStopping(false);
    if (run.dropped) return;
    setState({ status: 'ended', ask: run.ask, opId, end });
  }, []);

  const ask = useCallback(
    (openBrowser: boolean, ack?: UnhealthyAck): void => {
      if (scope.gone()) return;
      const ports = portsOfForm(formRef.current);
      if (!ports.open) return;
      const askAsk: AppOpenAsk = {
        workload,
        containerPort: ports.containerPort,
        localPort: ports.localPort,
        openBrowser,
      };
      const previous = runRef.current;
      if (previous !== null) retire(previous);
      const run: Run = {
        ask: askAsk,
        opId: null,
        dropped: false,
        ended: false,
        cancelRequested: false,
        stopRequested: false,
        unwatch: null,
      };
      runRef.current = run;
      setStopping(false);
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
              const facts = decodeAppOpen(end.outcome.result);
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
            containerPort: run.ask.containerPort,
            localPort: run.ask.localPort,
            ack: ack ?? null,
            openBrowser: run.ask.openBrowser,
          });
        } catch (reason) {
          if (run.dropped) return; // The leave/supersede came first: a late refusal goes nowhere.
          run.ended = true;
          setStopping(false);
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
        if (run.stopRequested) {
          // Stop was pressed while the id was being answered: the request lands now, once.
          requestCancel(run);
        }
        setState({ status: 'running', ask: run.ask, opId });
        watchRun();
      })();
    },
    [scope, port, target, registration, workload, retire, requestCancel, endRun],
  );

  const stop = useCallback((): void => {
    const run = runRef.current;
    if (run === null || run.dropped || run.ended) return;
    run.stopRequested = true;
    setStopping(true); // The address goes at once, before any terminal event arrives.
    if (run.opId === null) return; // The id is still answering: the stop lands when it does.
    requestCancel(run);
  }, [requestCancel]);

  const unhealthyEnd = ((): UnhealthyRefusal | null => {
    if (state.status !== 'ended') return null;
    const { end } = state;
    if (end.kind !== 'finished' || end.facts.open !== 'refused') return null;
    const { why } = end.facts;
    return why.why === 'unhealthy' ? why : null;
  })();

  const continueAnyway = useCallback((): void => {
    if (state.status !== 'ended' || unhealthyEnd === null) return;
    // The same selection's ask, with exactly the facts that were shown — the command's own
    // fresh read re-checks them and refuses again with the new facts if the cluster moved on.
    ask(state.ask.openBrowser, { sync: unhealthyEnd.sync, health: unhealthyEnd.health });
  }, [ask, state, unhealthyEnd]);

  // The pick is part of the run's scope: another pick ends the run and resets the view, so
  // one pick's address is never shown under another's.
  const pickRef = useRef(workload);
  useEffect(() => {
    if (pickRef.current === workload) return;
    pickRef.current = workload;
    const run = runRef.current;
    runRef.current = null;
    if (run !== null) retire(run);
    setStopping(false);
    setState({ status: 'idle' });
  }, [workload, retire]);

  // The view's end (back, section leave, a hidden tab) and the scope's end (the lock, the
  // tab's end) both close the section's lifetime: the owned process is cancelled — an ended
  // one discarded — and the view resets. Activity keeps a hidden tab mounted but unmounts
  // its effects, so this one effect is the whole leave.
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
      setStopping(false);
      setState({ status: 'idle' });
    };
  }, [scope, retire]);

  const followedId = state.status === 'running' || state.status === 'ended' ? state.opId : null;
  // The follower: the store's ONE subscription for this id — its replay, then events as they
  // happen (useOperation only reads; without this no ready fact arrives). Held while the run
  // is shown, its end included; released when the id changes or the view's effects end.
  useEffect(() => {
    if (followedId === null) return;
    return port.attach(followedId);
  }, [followedId, port]);
  const view = useOperation(followedId ?? NO_RUN);

  const ready = state.status === 'running' && !stopping ? (view?.ready ?? null) : null;
  const readyUrl = ready === null ? null : `http://localhost:${ready.localPort}`;

  return {
    state,
    view,
    form,
    setForm,
    portsOpen: portsOfForm(form).open,
    stopOpen: state.status === 'starting' || state.status === 'running',
    /** True from the Stop press until the terminal: the address is already gone. */
    stopping: stopping && (state.status === 'starting' || state.status === 'running'),
    ready,
    readyUrl,
    unhealthyEnd,
    ask,
    stop,
    continueAnyway,
  };
}
