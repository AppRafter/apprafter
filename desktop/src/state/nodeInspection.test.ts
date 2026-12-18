// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The B82 controller's own tests: the port is a typed local fake over the actual OpView/OpEnd
// shapes (no new IPC DTO, no Tauri, no harness), the positives are the four genuine generated
// node fixtures through their cloning selectors, the clock is an injected variable, and every
// cleanup refusal is observed through the mandatory sink. Every wait is an event the test
// drives (a resolved gate, a delivered OpView) — never a timer (GOTCHA-332).
import { describe, expect, test } from 'bun:test';
import type { NodeStatus } from '../ipc/generated/NodeStatus';
import type { OpId } from '../ipc/generated/OpId';
import type { Outcome } from '../ipc/generated/Outcome';
import type { UiError } from '../ipc/generated/UiError';
import { type NodeFixtureId, nodeOutcome } from '../ipc/mock/d5-fixtures';
import type { OpView } from '../ipc/operations';
import {
  createNodeInspectionController,
  type NodeInspectionCleanupFailure,
  type NodeInspectionPort,
  type NodeInspectionSnapshot,
} from './nodeInspection';

/**
 * A completed node outcome as the generated pack stores it, narrowed at runtime: the pack's
 * four node cases are all completed, and a pack that changed fails the test, never the check.
 */
const completedNodeFixture = (
  id: NodeFixtureId,
): Extract<Outcome<NodeStatus>, { status: 'completed' }> => {
  const outcome = nodeOutcome(id);
  if (outcome.status !== 'completed') {
    throw new Error(`the generated node pack ${id} is not a completed case`);
  }
  return outcome;
};

type Controller = ReturnType<typeof createNodeInspectionController>;

/** The next operation id, as the wire's own bare number; ids are unique per test run. */
let nextOpId: OpId = 1;

const isUiError = (reason: unknown): reason is UiError =>
  typeof reason === 'object' && reason !== null && 'message' in reason && 'fields' in reason;

/** The port's rejection conversion, as api.uiErrorOf does it: no new diagnostic code. */
const errorOf = (reason: unknown): UiError => {
  if (isUiError(reason)) return reason;
  return {
    code: null,
    message: reason instanceof Error ? reason.message : String(reason),
    help: null,
    causes: [],
    fields: {},
  };
};

/** One OpView over the actual operations-store shape; nothing is invented. */
const opView = (opId: OpId, over: Partial<OpView> = {}): OpView => ({
  opId,
  summary: null,
  stage: null,
  progress: null,
  lines: [],
  end: null,
  live: true,
  attachError: null,
  ...over,
});

const uiError = (message: string): UiError => ({
  code: 'test-only',
  message,
  help: null,
  causes: [],
  fields: {},
});

interface PortHarness {
  readonly port: NodeInspectionPort;
  readonly startCalls: string[];
  /** The OpIds a follow was asked to follow, in registration order. */
  readonly followCalls: OpId[];
  /** The release handles the port answered, in call order (per id). */
  readonly releases: OpId[];
  readonly cancelCalls: OpId[];
  readonly discardCalls: OpId[];
  readonly failures: NodeInspectionCleanupFailure[];
  /** Deliver a view to the still-registered onView of that id, as the store would. */
  readonly deliver: (opId: OpId, view: OpView) => void;
  /** Replace one behavior for one test; every default is honest. */
  setStart(behavior: (target: string) => Promise<OpId>): void;
  setCancel(behavior: (opId: OpId) => Promise<void>): void;
  setDiscard(behavior: (opId: OpId) => Promise<void>): void;
  setFollow(behavior: (opId: OpId, onView: (view: OpView) => void) => () => void): void;
}

const makePort = (): PortHarness => {
  const startCalls: string[] = [];
  const followCalls: OpId[] = [];
  const releases: OpId[] = [];
  const cancelCalls: OpId[] = [];
  const discardCalls: OpId[] = [];
  const failures: NodeInspectionCleanupFailure[] = [];
  const followers = new Map<OpId, (view: OpView) => void>();
  let start = (_target: string): Promise<OpId> => Promise.resolve(nextOpId++);
  let cancel = (_opId: OpId): Promise<void> => Promise.resolve();
  let discard = (_opId: OpId): Promise<void> => Promise.resolve();
  let follow = (opId: OpId, onView: (view: OpView) => void): (() => void) => {
    followCalls.push(opId);
    followers.set(opId, onView);
    return () => {
      releases.push(opId);
    };
  };
  const port: NodeInspectionPort = {
    start: (target) => {
      startCalls.push(target);
      return start(target);
    },
    follow: (opId, onView) => follow(opId, onView),
    cancel: (opId) => {
      cancelCalls.push(opId);
      return cancel(opId);
    },
    discard: (opId) => {
      discardCalls.push(opId);
      return discard(opId);
    },
    errorOf,
    onCleanupError: (failure) => {
      failures.push(failure);
    },
  };
  return {
    port,
    startCalls,
    followCalls,
    releases,
    cancelCalls,
    discardCalls,
    failures,
    deliver: (opId, view) => {
      const onView = followers.get(opId);
      // A delivery to an id the store never followed is a test bug, not a run's fact.
      expect(onView).toBeDefined();
      if (onView !== undefined) onView(view);
    },
    setStart: (behavior) => {
      start = behavior;
    },
    setCancel: (behavior) => {
      cancel = behavior;
    },
    setDiscard: (behavior) => {
      discard = behavior;
    },
    setFollow: (behavior) => {
      follow = behavior;
    },
  };
};

/** The controlled start whose answer is an event the test decides, never a timer. */
const gate = (): {
  readonly promise: Promise<OpId>;
  readonly resolve: (id: OpId) => void;
  readonly reject: (reason: unknown) => void;
} => {
  let resolve!: (id: OpId) => void;
  let reject!: (reason: unknown) => void;
  const promise = new Promise<OpId>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
};

/** The opId a test requires at an index; a missing delivery is a test bug, so it throws. */
const followedId = (calls: readonly OpId[], index: number): OpId => {
  const opId = calls.at(index);
  if (opId === undefined) throw new Error('the test expected this run to be followed');
  return opId;
};

interface Driver {
  readonly port: PortHarness;
  readonly ctrl: Controller;
  readonly target: string;
  time: number;
  readonly snap: {
    readonly starting: boolean;
    readonly inspection: NodeInspectionSnapshot['inspection'];
    readonly phase: NodeInspectionSnapshot['inspection']['phase'];
  };
}

const makeDriver = (target = 'target-a', time = 1_700_000_000_000): Driver => {
  const port = makePort();
  let driverTime = time;
  const controller = createNodeInspectionController({
    target,
    port: port.port,
    now: () => driverTime,
  });
  const snap = {
    get starting(): boolean {
      return controller.snapshot().starting;
    },
    get inspection(): NodeInspectionSnapshot['inspection'] {
      return controller.snapshot().inspection;
    },
    get phase(): NodeInspectionSnapshot['inspection']['phase'] {
      return controller.snapshot().inspection.phase;
    },
  };
  return {
    port,
    ctrl: controller,
    target,
    get time() {
      return driverTime;
    },
    set time(value: number) {
      driverTime = value;
    },
    snap,
  };
};

/** Drain the resolved microtasks of one awaited step; a hang fails the test's own expect. */
const settle = async (): Promise<void> => {
  for (let i = 0; i < 50; i += 1) await Promise.resolve();
};

const fixtureIds: readonly NodeFixtureId[] = [
  'node-active-full',
  'node-api-active-ssh-unavailable',
  'node-kube-unavailable-ssh-active',
  'node-no-address',
];

describe('NodeInspectionController: once per lifetime, refresh and no overlap', () => {
  test('the first open starts once; later opens never start again, poll or overlap', async () => {
    const d = makeDriver();
    d.ctrl.open();
    await settle();
    expect(d.snap.phase.kind).toBe('running');
    const opId = followedId(d.port.followCalls, 0);
    d.ctrl.open();
    d.ctrl.open();
    await settle();
    expect(d.port.startCalls).toEqual([d.target]);
    expect(d.port.followCalls).toEqual([opId]);
  });

  test('refresh before the first open, while pending and while running starts and cancels nothing', async () => {
    const d = makeDriver();
    d.ctrl.refresh(); // before the first open: nothing at all
    await settle();
    expect(d.port.startCalls).toEqual([]);
    const started = gate();
    const lateId = nextOpId;
    d.port.setStart(() => started.promise);
    d.ctrl.open();
    expect(d.snap.starting).toBe(true);
    expect(d.snap.phase).toEqual({ kind: 'idle' });
    d.ctrl.refresh(); // while pending: no overlap
    started.resolve(lateId);
    await settle();
    const opId = followedId(d.port.followCalls, 0);
    expect(opId).toBe(lateId);
    d.port.deliver(
      opId,
      opView(opId, { stage: { index: 1, total: 2, title: 'Reading the node' } }),
    );
    d.ctrl.refresh(); // while running: no overlap, no cancel
    await settle();
    expect(d.port.startCalls.length).toBe(1);
    expect(d.port.followCalls).toEqual([opId]);
    expect(d.port.cancelCalls).toEqual([]);
  });

  test('an open whose start was refused shows one failed phase; only an explicit refresh retries', async () => {
    const d = makeDriver();
    const refusal = uiError('the node status could not be started');
    d.port.setStart(() => Promise.reject(refusal));
    d.ctrl.open();
    await settle();
    const phase = d.snap.phase;
    expect(phase.kind).toBe('failed');
    if (phase.kind === 'failed') {
      expect(phase.id).toBeNull();
      expect(phase.error).toBe(refusal);
    }
    expect(d.snap.starting).toBe(false);
    d.ctrl.open();
    await settle();
    expect(d.port.startCalls.length).toBe(1); // an open never hides a retry
    d.port.setStart(() => Promise.resolve(nextOpId++));
    d.ctrl.refresh();
    await settle();
    expect(d.port.startCalls.length).toBe(2);
    expect(d.snap.phase.kind).toBe('running');
  });

  test('refresh after completion discards the ended operation once and keeps the prior result', async () => {
    const d = makeDriver();
    d.ctrl.open();
    await settle();
    const opId = followedId(d.port.followCalls, 0);
    const fixture = completedNodeFixture('node-active-full');
    d.port.deliver(opId, opView(opId, { end: { state: 'finished', outcome: fixture } }));
    const prior = d.snap.inspection.lastCompleted;
    expect(prior).not.toBeNull();
    d.ctrl.refresh();
    // Synchronous: the retirement asks the discard of the ended operation, never a cancel.
    expect(d.port.discardCalls).toEqual([opId]);
    expect(d.port.cancelCalls).toEqual([]);
    await settle();
    expect(d.snap.inspection.lastCompleted).toBe(prior);
    expect(d.snap.phase.kind).toBe('running');
    expect(d.snap.starting).toBe(false);
  });

  test('the retained previous result survives pending, running, a failed start and a failed event', async () => {
    const d = makeDriver();
    d.ctrl.open();
    await settle();
    const opId = followedId(d.port.followCalls, 0);
    const fixture = completedNodeFixture('node-active-full');
    d.port.deliver(opId, opView(opId, { end: { state: 'finished', outcome: fixture } }));
    const prior = d.snap.inspection.lastCompleted;
    d.ctrl.refresh();
    expect(d.snap.starting).toBe(true);
    expect(d.snap.inspection.lastCompleted).toBe(prior); // pending
    await settle();
    expect(d.snap.inspection.lastCompleted).toBe(prior); // running
    const refusal = uiError('the second run could not start');
    d.port.setStart(() => Promise.reject(refusal));
    d.ctrl.refresh();
    await settle();
    expect(d.snap.inspection.lastCompleted).toBe(prior); // failed start
    const failedId = followedId(d.port.followCalls, d.port.followCalls.length - 1);
    const failure = uiError('the node status failed on this target');
    d.port.deliver(failedId, opView(failedId, { end: { state: 'failed', error: failure } }));
    expect(d.snap.inspection.lastCompleted).toBe(prior); // failed event
  });
});

describe('NodeInspectionController: the four genuine fixtures carry their exact selves', () => {
  for (const fixtureId of fixtureIds) {
    test(`the genuine ${fixtureId} outcome lands as the same object with its own receipt time`, async () => {
      const d = makeDriver();
      const fixture = completedNodeFixture(fixtureId);
      d.ctrl.open();
      await settle();
      const opId = followedId(d.port.followCalls, 0);
      d.port.deliver(opId, opView(opId, { end: { state: 'finished', outcome: fixture } }));
      const view = d.snap.inspection;
      expect(view.phase).toEqual({ kind: 'settled', id: opId });
      const completed = view.lastCompleted;
      expect(completed).not.toBeNull();
      if (completed === null) return;
      // Identity: the decoder returned the exact input object, never a clone or rebuild.
      expect(completed.outcome).toBe(fixture);
      // Truth against the generated pack: the same data a fresh clone answers.
      expect(completed.outcome).toEqual(completedNodeFixture(fixtureId));
      expect(completed.at).toBe(d.time);
    });
  }

  test('a completed no-address answer is a genuine completed result like the others', async () => {
    const d = makeDriver();
    const fixture = completedNodeFixture('node-no-address');
    d.ctrl.open();
    await settle();
    const opId = followedId(d.port.followCalls, 0);
    d.port.deliver(opId, opView(opId, { end: { state: 'finished', outcome: fixture } }));
    const completed = d.snap.inspection.lastCompleted;
    expect(completed).not.toBeNull();
    if (completed === null) return;
    expect(completed.outcome.status).toBe('completed');
    expect(completed.outcome.result.status).toBe('no_address');
  });

  test('the receipt time is stamped exactly once; a stale duplicate terminal changes nothing', async () => {
    const d = makeDriver();
    const fixture = completedNodeFixture('node-active-full');
    d.ctrl.open();
    await settle();
    const opId = followedId(d.port.followCalls, 0);
    d.port.deliver(opId, opView(opId, { end: { state: 'finished', outcome: fixture } }));
    const completed = d.snap.inspection.lastCompleted;
    // A second terminal, and a stale replay with the same contents: both ignored.
    d.port.deliver(opId, opView(opId, { end: { state: 'finished', outcome: fixture } }));
    expect(d.snap.inspection.lastCompleted).toBe(completed);
    expect(d.snap.phase).toEqual({ kind: 'settled', id: opId });
    expect(d.snap.inspection.lastCompleted?.at).toBe(1_700_000_000_000);
    expect(d.port.discardCalls).toEqual([]); // owned until it is retired or disposed
  });
});

describe('NodeInspectionController: honest failures and cancellations', () => {
  test('a cancelled outcome is the cancelled phase and keeps the previous completed result', async () => {
    const d = makeDriver();
    d.ctrl.open();
    await settle();
    const opId = followedId(d.port.followCalls, 0);
    const fixture = completedNodeFixture('node-active-full');
    d.port.deliver(opId, opView(opId, { end: { state: 'finished', outcome: fixture } }));
    const prior = d.snap.inspection.lastCompleted;
    d.ctrl.refresh();
    await settle();
    const opId2 = followedId(d.port.followCalls, 1);
    d.port.deliver(
      opId2,
      opView(opId2, {
        end: { state: 'cancelled', outcome: { status: 'cancelled', cleaned: [], left: [] } },
      }),
    );
    const phase = d.snap.phase;
    expect(phase.kind).toBe('cancelled');
    if (phase.kind === 'cancelled') expect(phase.id).toBe(opId2);
    expect(d.snap.inspection.lastCompleted).toBe(prior);
  });

  test('a failed op event keeps the previous result and carries the store error as its own', async () => {
    const d = makeDriver();
    d.ctrl.open();
    await settle();
    const opId = followedId(d.port.followCalls, 0);
    const fixture = completedNodeFixture('node-active-full');
    d.port.deliver(opId, opView(opId, { end: { state: 'finished', outcome: fixture } }));
    const prior = d.snap.inspection.lastCompleted;
    d.ctrl.refresh();
    await settle();
    const opId2 = followedId(d.port.followCalls, 1);
    const failure = uiError('the node status failed on this target');
    d.port.deliver(opId2, opView(opId2, { end: { state: 'failed', error: failure } }));
    const phase = d.snap.phase;
    expect(phase.kind).toBe('failed');
    if (phase.kind === 'failed') {
      expect(phase.id).toBe(opId2);
      expect(phase.error).toBe(failure);
    }
    expect(d.snap.inspection.lastCompleted).toBe(prior);
  });

  test('an attach break fails the phase with the store error, releases once and cancels once', async () => {
    const d = makeDriver();
    d.ctrl.open();
    await settle();
    const opId = followedId(d.port.followCalls, 0);
    const breakError = uiError('the operation could not be followed');
    d.port.deliver(opId, opView(opId, { attachError: breakError }));
    const phase = d.snap.phase;
    expect(phase.kind).toBe('failed');
    if (phase.kind === 'failed') {
      expect(phase.id).toBe(opId);
      expect(phase.error).toBe(breakError);
    }
    expect(d.port.releases).toEqual([opId]);
    expect(d.port.cancelCalls).toEqual([opId]);
    expect(d.port.discardCalls).toEqual([]);
    // The deaf run hears nothing more, not even its own end.
    const fixture = completedNodeFixture('node-active-full');
    d.port.deliver(opId, opView(opId, { end: { state: 'finished', outcome: fixture } }));
    expect(d.snap.phase.kind).toBe('failed');
  });

  test('an invalid finished shape is an honest failed phase over the decoder error, prior kept', async () => {
    const d = makeDriver();
    d.ctrl.open();
    await settle();
    const opId = followedId(d.port.followCalls, 0);
    const fixture = completedNodeFixture('node-active-full');
    d.port.deliver(opId, opView(opId, { end: { state: 'finished', outcome: fixture } }));
    const prior = d.snap.inspection.lastCompleted;
    d.ctrl.refresh();
    await settle();
    const opId2 = followedId(d.port.followCalls, 1);
    d.port.deliver(
      opId2,
      opView(opId2, { end: { state: 'finished', outcome: { status: 'completed', result: 42 } } }),
    );
    const phase = d.snap.phase;
    expect(phase.kind).toBe('failed');
    if (phase.kind === 'failed') {
      expect(phase.id).toBe(opId2);
      expect(phase.error.message).toBe('The node inspection returned an invalid result.');
    }
    expect(d.snap.inspection.lastCompleted).toBe(prior);
  });

  test('a synchronous follow throw is an honest failed run whose operation is cancelled once', async () => {
    const d = makeDriver();
    const boom = uiError('the follow could not be registered');
    d.port.setFollow((opId) => {
      d.port.followCalls.push(opId);
      throw boom;
    });
    d.ctrl.open();
    await settle();
    const phase = d.snap.phase;
    expect(phase.kind).toBe('failed');
    if (phase.kind === 'failed') expect(phase.error).toBe(boom);
    const opId = followedId(d.port.followCalls, 0);
    expect(d.port.cancelCalls).toEqual([opId]);
  });

  test('stage and progress pass through as the store gave them; wrong-id views never speak', async () => {
    const d = makeDriver();
    d.ctrl.open();
    await settle();
    const opId = followedId(d.port.followCalls, 0);
    const stage = { index: 2, total: 3, title: 'Reading the node over SSH' };
    const progress = { done: 4, total: null, unit: 'checks' };
    d.port.deliver(opId, opView(opId, { stage, progress }));
    expect(d.snap.phase).toEqual({ kind: 'running', id: opId, stage, progress });
    // A view that claims another operation id, terminal or not, is nobody's fact here.
    const fixture = completedNodeFixture('node-active-full');
    d.port.deliver(opId, opView(opId + 99, { end: { state: 'finished', outcome: fixture } }));
    expect(d.snap.phase.kind).toBe('running');
    expect(d.snap.inspection.lastCompleted).toBeNull();
    expect(d.port.startCalls.length).toBe(1);
  });
});

describe('NodeInspectionController: dispose ends the whole lifetime synchronously', () => {
  test('dispose before open closes everything; open and refresh afterwards do nothing', () => {
    const d = makeDriver();
    d.ctrl.dispose();
    expect(d.snap.starting).toBe(false);
    expect(d.snap.inspection).toEqual({
      target: d.target,
      phase: { kind: 'idle' },
      lastCompleted: null,
    });
    d.ctrl.open();
    d.ctrl.refresh();
    expect(d.port.startCalls).toEqual([]);
    expect(d.port.releases).toEqual([]);
    expect(d.port.failures).toEqual([]);
  });

  test('dispose clears state synchronously, notifies listeners with the empty view, and is idempotent', async () => {
    const d = makeDriver();
    d.ctrl.open();
    await settle();
    const opId = followedId(d.port.followCalls, 0);
    const fixture = completedNodeFixture('node-active-full');
    d.port.deliver(opId, opView(opId, { end: { state: 'finished', outcome: fixture } }));
    expect(d.snap.phase.kind).toBe('settled');
    const seen: NodeInspectionSnapshot[] = [];
    d.ctrl.subscribe(() => seen.push(d.ctrl.snapshot()));
    d.ctrl.dispose();
    // Synchronous, before any await: nothing sensitive stays.
    expect(d.snap.inspection).toEqual({
      target: d.target,
      phase: { kind: 'idle' },
      lastCompleted: null,
    });
    expect(d.snap.starting).toBe(false);
    expect(seen.length).toBe(1);
    const last = seen.at(-1);
    expect(last?.inspection.lastCompleted).toBeNull();
    d.ctrl.dispose(); // a second dispose changes nothing
    expect(d.port.failures).toEqual([]);
  });

  test('a pending start resolved after dispose is cancelled once with one discard attempt, never followed', async () => {
    const d = makeDriver();
    const started = gate();
    const lateId = nextOpId;
    d.port.setStart(() => started.promise);
    const refuser = uiError('the store has not ended this operation');
    d.port.setDiscard(() => Promise.reject(refuser));
    d.ctrl.open();
    d.ctrl.dispose();
    expect(d.port.startCalls).toEqual([d.target]);
    started.resolve(lateId);
    await settle();
    expect(d.port.followCalls).toEqual([]);
    expect(d.port.cancelCalls).toEqual([lateId]);
    expect(d.port.discardCalls).toEqual([lateId]);
    // The refused discard is the sink's fact alone, and nothing was restored.
    expect(d.port.failures).toEqual([{ kind: 'discard', opId: lateId, reason: refuser }]);
    expect(d.snap.inspection).toEqual({
      target: d.target,
      phase: { kind: 'idle' },
      lastCompleted: null,
    });
  });

  test('a pending start rejected after dispose leaves nothing behind and restores nothing', async () => {
    const d = makeDriver();
    const started = gate();
    d.port.setStart(() => started.promise);
    d.ctrl.open();
    d.ctrl.dispose();
    started.reject(uiError('the start was refused'));
    await settle();
    expect(d.port.followCalls).toEqual([]);
    expect(d.port.cancelCalls).toEqual([]);
    expect(d.port.discardCalls).toEqual([]);
    expect(d.snap.inspection).toEqual({
      target: d.target,
      phase: { kind: 'idle' },
      lastCompleted: null,
    });
  });

  test("dispose while running cancels once, never discards, releases once; a refused cancel is only the sink's fact", async () => {
    const d = makeDriver();
    d.ctrl.open();
    await settle();
    const opId = followedId(d.port.followCalls, 0);
    const refuser = uiError('the cancel request was refused');
    d.port.setCancel(() => Promise.reject(refuser));
    d.ctrl.dispose();
    expect(d.snap.phase).toEqual({ kind: 'idle' });
    expect(d.port.releases).toEqual([opId]);
    expect(d.port.cancelCalls).toEqual([opId]);
    expect(d.port.discardCalls).toEqual([]);
    await settle();
    expect(d.port.failures).toEqual([{ kind: 'cancel', opId, reason: refuser }]);
    expect(d.snap.inspection.lastCompleted).toBeNull(); // no restoration of state
  });

  test('dispose after completion discards the ended operation and asks no cancel', async () => {
    const d = makeDriver();
    d.ctrl.open();
    await settle();
    const opId = followedId(d.port.followCalls, 0);
    const fixture = completedNodeFixture('node-active-full');
    d.port.deliver(opId, opView(opId, { end: { state: 'finished', outcome: fixture } }));
    d.ctrl.dispose();
    await settle();
    expect(d.port.discardCalls).toEqual([opId]);
    expect(d.port.cancelCalls).toEqual([]);
  });

  test('a close inside the synchronous replay window releases the follow handle exactly once', async () => {
    const d = makeDriver();
    let disposeNow: () => void = () => {};
    d.port.setFollow((opId, onView) => {
      d.port.followCalls.push(opId);
      const fixture = completedNodeFixture('node-active-full');
      onView(opView(opId, { end: { state: 'finished', outcome: fixture } }));
      disposeNow();
      return () => {
        d.port.releases.push(opId);
      };
    });
    d.ctrl.open();
    disposeNow = d.ctrl.dispose;
    await settle();
    const opId = followedId(d.port.followCalls, 0);
    expect(d.port.releases).toEqual([opId]);
    expect(d.snap.inspection).toEqual({
      target: d.target,
      phase: { kind: 'idle' },
      lastCompleted: null,
    });
  });
});

describe('NodeInspectionController: guards, lifetimes and isolation', () => {
  test('callbacks routed to a disposed lifetime are ignored: no follow, no restore, no new start', async () => {
    const d = makeDriver();
    d.ctrl.open();
    await settle();
    const opId = followedId(d.port.followCalls, 0);
    d.ctrl.dispose();
    const fixture = completedNodeFixture('node-active-full');
    d.port.deliver(opId, opView(opId, { end: { state: 'finished', outcome: fixture } }));
    expect(d.snap.inspection.lastCompleted).toBeNull();
    expect(d.snap.phase).toEqual({ kind: 'idle' });
    d.port.deliver(opId, opView(opId, { stage: { index: 1, total: 2, title: 'late' } }));
    expect(d.snap.phase).toEqual({ kind: 'idle' });
    expect(d.port.startCalls.length).toBe(1);
  });

  test("after a refresh, the retired run's late terminal cannot resurrect or re-stamp", async () => {
    const d = makeDriver();
    d.ctrl.open();
    await settle();
    const opId = followedId(d.port.followCalls, 0);
    const fixture = completedNodeFixture('node-active-full');
    d.port.deliver(opId, opView(opId, { end: { state: 'finished', outcome: fixture } }));
    const checked = d.snap.inspection.lastCompleted;
    expect(checked?.at).toBe(d.time);
    d.ctrl.refresh();
    await settle();
    d.time += 5_000;
    d.port.deliver(opId, opView(opId, { end: { state: 'finished', outcome: fixture } }));
    expect(d.snap.inspection.lastCompleted).toBe(checked);
    expect(d.snap.inspection.lastCompleted?.at).toBe(d.time - 5_000);
  });

  test('events for the wrong operation id never touch the run, whatever they carry', async () => {
    const d = makeDriver();
    d.ctrl.open();
    await settle();
    const opId = followedId(d.port.followCalls, 0);
    const stage = { index: 1, total: 2, title: 'Reading the node over SSH' };
    d.port.deliver(opId, opView(opId, { stage }));
    const fixture = completedNodeFixture('node-active-full');
    d.port.deliver(opId, opView(opId + 1, { end: { state: 'finished', outcome: fixture } }));
    expect(d.snap.phase).toEqual({ kind: 'running', id: opId, stage, progress: null });
    expect(d.snap.inspection.lastCompleted).toBeNull();
  });

  test('starting is a local marker only: the idle phase keeps no id until the start answers', async () => {
    const d = makeDriver();
    const started = gate();
    d.port.setStart(() => started.promise);
    d.ctrl.open();
    expect(d.snap.starting).toBe(true);
    expect(d.snap.inspection.phase).toEqual({ kind: 'idle' });
    expect(d.snap.inspection.target).toBe(d.target);
    d.ctrl.open(); // no second start while starting
    const lateId = nextOpId;
    started.resolve(lateId);
    await settle();
    expect(d.snap.starting).toBe(false);
    expect(d.port.startCalls.length).toBe(1);
    expect(d.snap.phase.kind).toBe('running');
  });

  test("two controllers on two targets are isolated: one's events and dispose never touch the other", async () => {
    const a = makeDriver('target-a');
    const b = makeDriver('target-b');
    a.ctrl.open();
    await settle();
    const opId = followedId(a.port.followCalls, 0);
    const fixture = completedNodeFixture('node-active-full');
    a.port.deliver(opId, opView(opId, { end: { state: 'finished', outcome: fixture } }));
    expect(a.snap.phase.kind).toBe('settled');
    expect(b.snap.phase).toEqual({ kind: 'idle' });
    expect(b.snap.inspection.target).toBe('target-b');
    a.ctrl.dispose();
    expect(b.snap.phase).toEqual({ kind: 'idle' });
    b.ctrl.open();
    await settle();
    expect(b.snap.phase.kind).toBe('running');
    expect(a.port.startCalls).toEqual(['target-a']);
    expect(b.port.startCalls).toEqual(['target-b']);
  });

  test("a fresh lifetime after dispose is out of reach of the old object's callbacks and controls", async () => {
    const a = makeDriver('target-a');
    a.ctrl.open();
    await settle();
    const opId = followedId(a.port.followCalls, 0);
    a.ctrl.dispose();
    const b = makeDriver('target-a');
    // The old controller's controls and callbacks route only into its own closed lifetime.
    a.ctrl.open();
    a.ctrl.refresh();
    const fixture = completedNodeFixture('node-active-full');
    a.port.deliver(opId, opView(opId, { end: { state: 'finished', outcome: fixture } }));
    a.port.deliver(opId, opView(opId, { stage: { index: 1, total: 1, title: 'late' } }));
    await settle();
    expect(a.port.startCalls.length).toBe(1);
    expect(b.snap.inspection).toEqual({
      target: 'target-a',
      phase: { kind: 'idle' },
      lastCompleted: null,
    });
    expect(b.port.startCalls).toEqual([]);
    b.ctrl.open();
    await settle();
    expect(b.snap.phase.kind).toBe('running');
  });
});
