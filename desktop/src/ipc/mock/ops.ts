// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// A stand-in for Rust's OperationManager (desktop/src-tauri/src/ops/manager.rs), as far as a
// page can tell: plans by op id that run once on op_execute (a destructive one after the
// gesture), reads that start at once, events through the page's Channel in order, a replay for a
// late op_subscribe, op_cancel, op_discard, op_list, and Rust's lock hook (`transition`).
import type { Channel, InvokeArgs } from '@tauri-apps/api/core';
import { DESKTOP_ERROR_CODES } from '../generated/errors';
import type { OpEvent } from '../generated/OpEvent';
import type { OpId } from '../generated/OpId';
import type { OpState } from '../generated/OpState';
import type { OpSummary } from '../generated/OpSummary';
import type { PlanView } from '../generated/PlanView';
import type { Subscribed } from '../generated/Subscribed';
import type { SubscriptionId } from '../generated/SubscriptionId';
import type { JsonValue } from '../generated/serde_json/JsonValue';
import type { UiError } from '../generated/UiError';

/** Rust's PLAN_TTL_MS (ops.test.ts holds the two equal): a plan runs within 10 minutes. */
export const MOCK_PLAN_TTL_MS = 10 * 60 * 1000;

export type MockResult = { readonly result: JsonValue } | { readonly error: UiError };

/** What a mock operation does when it runs: its events, then how it ends (asked only then). */
export interface MockRun {
  readonly events?: readonly OpEvent[];
  readonly end: () => MockResult;
  /**
   * A follow (`op_start_app_logs`, WI-1065): the events stream, then the operation
   * STAYS RUNNING — only the page's `op_cancel`, a lock, or the harness's own
   * cancel settles it. `end` is never called by itself, as Rust's follow never
   * ends but by a stop; a finite run (the default) ends after its events, as it
   * always has.
   */
  readonly hold?: boolean;
}

export interface MockOpsOptions {
  /** How long an operation takes before it reports: dev mode shows it running; tests use 0. */
  readonly delayMs: number;
  /**
   * A destructive plan's gesture: resolves when verified, rejects as op_execute would. Every
   * refusal it makes is one after which Rust keeps the plan (a wrong password, the back-off,
   * the other way to ask), so a rejection leaves the plan waiting for another try.
   */
  readonly gesture: (password: string | undefined) => Promise<void>;
  /**
   * A plan whose gesture is the target store's secret (D.4a T76): resolves when `password` opens
   * the store, rejects as op_execute would — no field (`use_password_field`), a wrong secret, the
   * back-off — and every refusal keeps the plan.
   */
  readonly storeSecret?: (password: string | undefined) => Promise<void>;
}

/** One mock command's answer; exported for `targets.ts` and D.3e's `flows.ts`, which return `Record<string, Handler>`. */
export type Handler = (args: InvokeArgs | undefined) => unknown;

type OpCommand =
  | 'op_list'
  | 'op_subscribe'
  | 'op_unsubscribe'
  | 'op_cancel'
  | 'op_discard'
  | 'op_execute';

export interface MockOps {
  /**
   * The view's gesture follows the class: a destructive plan asks the OS. Rust's `register_plan` also asks it for a
   * bounded plan that requires a gesture (`requires_gesture`, an approval); pass `'os'` to register one.
   */
  registerPlan(
    view: Omit<PlanView, 'opId' | 'expiresAtMs' | 'gesture'>,
    run: MockRun,
    /** `store_secret`: destructive plan asks the store secret; `os`: bounded plan requires OS gesture. */
    gesture?: 'store_secret' | 'os',
  ): PlanView;
  startRead(title: string, target: string | null, run: MockRun): OpId;
  /**
   * The held-IPC harness settles a running read early (WI-816): its own run for a value, the
   * given reason as the failure, or Rust's cancelled end. Unknown, ended and non-read ids
   * are inert — an unknown late id starts nothing and changes nothing.
   */
  settleRead(
    opId: OpId,
    outcome: { kind: 'value' } | { kind: 'refusal'; reason: string } | { kind: 'cancel' },
  ): void;
  /** Rust's lock hook, on every lock and unlock. */
  transition(): void;
  readonly handlers: Readonly<Record<OpCommand, Handler>>;
}

interface Sink {
  readonly id: SubscriptionId;
  readonly channel: Channel<OpEvent>;
  next: number;
}

interface Plan {
  readonly view: PlanView;
  readonly run: MockRun;
  sinks: Sink[];
}

/** A destructive plan while its gesture is asked: out of the plans, so it cannot run twice. */
interface Prompt {
  readonly plan: Plan;
  /** A cancel or a lock came while asking: the plan is refused, whatever the answer. */
  refused: boolean;
}

interface Op {
  summary: OpSummary;
  readonly events: OpEvent[];
  sinks: Sink[];
  ended: boolean;
  /** Started by startRead; a lock cancels it. An executed plan runs on. */
  readonly read: boolean;
  /** The run a read is waiting on; the harness may settle it early (WI-816). */
  run?: MockRun;
}

interface OpArgs {
  readonly opId: OpId;
  readonly onEvent: Channel<OpEvent>;
  readonly subscription: SubscriptionId;
  readonly password?: string;
}

/** The op commands' arguments, as api.ts sends them (camelCase, the Channel object itself). */
const argsOf = (args: InvokeArgs | undefined) => (args ?? {}) as unknown as OpArgs;

const internals = () =>
  (
    window as unknown as {
      __TAURI_INTERNALS__?: { runCallback?: (id: number, data: unknown) => void };
    }
  ).__TAURI_INTERNALS__;

/** Rust's side of a Channel: message `index`, counted per channel from 0. */
function send(sink: Sink, message: OpEvent) {
  // After clearMocks (a test ended) a late timer finds no IPC to send through.
  internals()?.runCallback?.(sink.channel.id, { index: sink.next, message });
  sink.next += 1;
}

function fanOut(sinks: readonly Sink[], event: OpEvent) {
  for (const sink of sinks) send(sink, event);
}

// DesktopError's texts and fields (desktop/src-tauri/src/errors.rs).
const desktopError = (
  code: string,
  message: string,
  help: string | null,
  fields: UiError['fields'] = {},
): UiError => ({ code, message, help, causes: [], fields });

const planNotFound = (opId: OpId) =>
  desktopError(
    DESKTOP_ERROR_CODES.PLAN_NOT_FOUND,
    `operation ${opId} has no pending plan`,
    'It already ran, was discarded, or was dropped when AppRafter locked; plan it again.',
    { opId },
  );

const planExpired = (opId: OpId) =>
  desktopError(
    DESKTOP_ERROR_CODES.PLAN_EXPIRED,
    `the plan for operation ${opId} expired`,
    'A plan is valid for 10 minutes; plan it again.',
    { opId },
  );

const LOCKED = desktopError(
  DESKTOP_ERROR_CODES.LOCKED,
  'AppRafter is locked',
  'Unlock AppRafter to continue.',
);

const AUTH_CANCELLED = desktopError(
  DESKTOP_ERROR_CODES.AUTH_CANCELLED,
  'authentication was cancelled',
  null,
);

const CANCELLED: OpEvent = {
  kind: 'finished',
  outcome: { status: 'cancelled', cleaned: [], left: [] },
};

export function createMockOps(options: MockOpsOptions): MockOps {
  const plans = new Map<OpId, Plan>();
  const prompts = new Map<OpId, Prompt>();
  const ops = new Map<OpId, Op>();
  // One counter for plans and reads, as Rust's: an executed plan keeps its id.
  let nextOpId = 0;
  let nextSubscription = 0;

  const sinkFor = (channel: Channel<OpEvent>): Sink => {
    nextSubscription += 1;
    return { id: nextSubscription, channel, next: 0 };
  };

  /** Keep the event for a later replay and send it to every subscriber. */
  const emit = (op: Op, event: OpEvent) => {
    op.events.push(event);
    fanOut(op.sinks, event);
  };

  /** End `op` once, with `event`: sent, kept, and the subscribers dropped. */
  const finish = (op: Op, event: OpEvent, state: OpState) => {
    if (op.ended) return;
    op.ended = true;
    emit(op, event);
    op.sinks = [];
    op.summary = { ...op.summary, state };
  };

  const launch = (op: Op, run: MockRun) => {
    setTimeout(() => {
      if (op.ended) return;
      for (const event of run.events ?? []) emit(op, event);
      // A held follow has streamed and stays running: no self-end exists to ask.
      if (run.hold === true) return;
      const end = run.end();
      if ('result' in end) {
        const outcome = { status: 'completed', result: end.result } as const;
        finish(op, { kind: 'finished', outcome }, 'finished');
      } else {
        finish(op, { kind: 'failed', error: end.error }, 'failed');
      }
    }, options.delayMs);
  };

  // The held-IPC harness (WI-816): settle a running READ early — value runs the read's own
  // end now, a refusal fails with the reason, a cancel ends cancelled. Unknown, ended and
  // non-read ids are inert, as every mock boundary is.
  const settleRead = (
    opId: OpId,
    outcome: { kind: 'value' } | { kind: 'refusal'; reason: string } | { kind: 'cancel' },
  ): void => {
    const op = ops.get(opId);
    if (op === undefined || op.ended || !op.read || op.run === undefined) return;
    if (outcome.kind === 'cancel') {
      finish(op, CANCELLED, 'cancelled');
    } else if (outcome.kind === 'refusal') {
      finish(
        op,
        {
          kind: 'failed',
          error: { code: null, message: outcome.reason, help: null, causes: [], fields: {} },
        },
        'failed',
      );
    } else {
      for (const event of op.run.events ?? []) emit(op, event);
      // A held follow stays held past its own events, exactly as launch leaves it.
      if (op.run.hold === true) return;
      const end = op.run.end();
      if ('result' in end) {
        const completed = { status: 'completed', result: end.result } as const;
        finish(op, { kind: 'finished', outcome: completed }, 'finished');
      } else {
        finish(op, { kind: 'failed', error: end.error }, 'failed');
      }
    }
  };

  const begin = (
    opId: OpId,
    title: string,
    target: string | null,
    read: boolean,
    sinks: Sink[],
    run: MockRun,
  ) => {
    const op: Op = {
      summary: { opId, title, target, state: 'running', startedAtMs: Date.now() },
      events: [],
      sinks,
      ended: false,
      read,
      run,
    };
    ops.set(opId, op);
    launch(op, run);
  };

  /** Ask the gesture of a destructive plan: resolves when it may run, rejects as Rust refuses. */
  const confirmed = async (plan: Plan, sink: Sink, password: string | undefined) => {
    const opId = plan.view.opId;
    const prompt: Prompt = { plan, refused: false };
    prompts.set(opId, prompt);
    try {
      const check =
        plan.view.gesture === 'store_secret' && options.storeSecret !== undefined
          ? options.storeSecret
          : options.gesture;
      await check(password);
    } catch (refusal) {
      prompts.delete(opId);
      if (!prompt.refused) {
        // Rust keeps the plan for another try under the same id; this call's sink goes.
        plan.sinks = plan.sinks.filter((s) => s !== sink);
        plans.set(opId, plan);
        throw refusal;
      }
    }
    prompts.delete(opId);
    if (!prompt.refused) return;
    fanOut(plan.sinks, { kind: 'failed', error: AUTH_CANCELLED });
    throw AUTH_CANCELLED;
  };

  const opExecute: Handler = async (args) => {
    const { opId, onEvent, password } = argsOf(args);
    const plan = plans.get(opId);
    if (plan === undefined) throw planNotFound(opId);
    plans.delete(opId);
    // As Rust's op_execute: this call's channel subscribes to the plan first.
    const sink = sinkFor(onEvent);
    plan.sinks.push(sink);
    if (Date.now() > plan.view.expiresAtMs) {
      const expired = planExpired(opId);
      fanOut(plan.sinks, { kind: 'failed', error: expired });
      throw expired;
    }
    if (plan.view.gesture !== 'none') await confirmed(plan, sink, password);
    begin(opId, plan.view.title, plan.view.target, false, plan.sinks, plan.run);
    return sink.id;
  };

  const opSubscribe: Handler = (args) => {
    const { opId, onEvent } = argsOf(args);
    const op = ops.get(opId);
    if (op !== undefined) {
      const sink = sinkFor(onEvent);
      if (!op.ended) op.sinks.push(sink);
      return { subscription: sink.id, replay: [...op.events] } satisfies Subscribed;
    }
    const plan = plans.get(opId) ?? prompts.get(opId)?.plan;
    if (plan === undefined) return Promise.reject(planNotFound(opId));
    const sink = sinkFor(onEvent);
    plan.sinks.push(sink);
    return { subscription: sink.id, replay: [] } satisfies Subscribed;
  };

  const opUnsubscribe: Handler = (args) => {
    const { opId, subscription } = argsOf(args);
    const holder = plans.get(opId) ?? prompts.get(opId)?.plan ?? ops.get(opId);
    if (holder !== undefined) holder.sinks = holder.sinks.filter((s) => s.id !== subscription);
    return null;
  };

  const opCancel: Handler = (args) => {
    const { opId } = argsOf(args);
    // A plan the page cancels goes without a word.
    if (plans.delete(opId)) return null;
    const prompt = prompts.get(opId);
    if (prompt !== undefined) {
      prompt.refused = true;
      return null;
    }
    const op = ops.get(opId);
    if (op === undefined) return Promise.reject(planNotFound(opId));
    finish(op, CANCELLED, 'cancelled');
    return null;
  };

  const opDiscard: Handler = (args) => {
    const { opId } = argsOf(args);
    if (plans.delete(opId)) return null;
    // A running operation is left alone: cancel it first.
    if (ops.get(opId)?.ended === true) ops.delete(opId);
    return null;
  };

  const opList: Handler = () =>
    [...ops.values()]
      .map((op) => op.summary)
      .sort((a, b) => b.startedAtMs - a.startedAtMs || b.opId - a.opId);

  return {
    registerPlan(view, run, gesture) {
      nextOpId += 1;
      const full: PlanView = {
        ...view,
        opId: nextOpId,
        expiresAtMs: Date.now() + MOCK_PLAN_TTL_MS,
        gesture:
          gesture === 'os'
            ? 'os'
            : gesture === 'store_secret'
              ? 'store_secret'
              : view.class !== 'destructive'
                ? 'none'
                : 'os',
      };
      plans.set(full.opId, { view: full, run, sinks: [] });
      return full;
    },
    startRead(title, target, run) {
      nextOpId += 1;
      begin(nextOpId, title, target, true, [], run);
      return nextOpId;
    },
    settleRead,
    transition() {
      // drop_all_plans: the pages that followed a plan hear it went; an open prompt is refused.
      for (const plan of plans.values()) fanOut(plan.sinks, { kind: 'failed', error: LOCKED });
      plans.clear();
      for (const prompt of prompts.values()) prompt.refused = true;
      // drop_all_subscribers: every subscription ends; the page follows again after an unlock.
      for (const prompt of prompts.values()) prompt.plan.sinks = [];
      for (const op of ops.values()) op.sinks = [];
      // cancel_reads: each running read ends cancelled on its own, after its subscribers went,
      // so its end reaches the replay only. Executed plans run on: they were confirmed.
      for (const op of ops.values()) if (op.read) finish(op, CANCELLED, 'cancelled');
    },
    handlers: {
      op_list: opList,
      op_subscribe: opSubscribe,
      op_unsubscribe: opUnsubscribe,
      op_cancel: opCancel,
      op_discard: opDiscard,
      op_execute: opExecute,
    },
  };
}
