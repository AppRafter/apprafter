// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The adapter's tests. The positive flows run the REAL canonical operations module over the
// existing inert Tauri mock harness (test/ipc.ts installHarness) and drive the genuine
// generated node fixtures through the WI-677 controller — the finished outcomes are the
// generated pack's own objects, never a hand-built report. The publish-order and setup-failure
// edgecases (a release's own synchronous publish, a throwing third-party onView, a malformed
// map key, a refused attach) go through narrow store fakes of the SAME public signatures, for
// races and failures alone — never to fake Core facts. Every wait is an event the test drives,
// never a timer (GOTCHA-332), and every refusal lands somewhere observed.
import { afterEach, describe, expect, test } from 'bun:test';
import { clearMocks } from '@tauri-apps/api/mocks';
import { IpcError, uiErrorOf } from '../ipc/api';
import type { NodeStatus } from '../ipc/generated/NodeStatus';
import type { OpEvent } from '../ipc/generated/OpEvent';
import type { OpId } from '../ipc/generated/OpId';
import type { Outcome } from '../ipc/generated/Outcome';
import type { Subscribed } from '../ipc/generated/Subscribed';
import { type NodeFixtureId, nodeOutcome } from '../ipc/mock/d5-fixtures';
import { type OpView, resetOperations } from '../ipc/operations';
import { cancelled, failed, installHarness, stage, uiError } from '../test/ipc';
import { settleIpc } from '../test/settle';
import {
  createNodeInspectionController,
  type NodeInspectionCleanupFailure,
  type NodeInspectionController,
} from './nodeInspection';
import {
  createNodeInspectionPort,
  type NodeInspectionOperationsStore,
} from './nodeInspectionOperations';

/** The next OpView over the store's own structural fields; no business data of any kind. */
const bareView = (opId: OpId): OpView => ({
  opId,
  summary: null,
  stage: null,
  progress: null,
  lines: [],
  end: null,
  live: false,
  attachError: null,
});

/** The generated node fixture catalog, exactly as the generated pack holds it. */
const NODE_IDS: readonly NodeFixtureId[] = [
  'node-active-full',
  'node-api-active-ssh-unavailable',
  'node-kube-unavailable-ssh-active',
  'node-no-address',
];

/** One completed node fixture, narrowed at runtime; a changed pack fails the test, not the check. */
const completedNodeFixture = (
  id: NodeFixtureId,
): Extract<Outcome<NodeStatus>, { status: 'completed' }> => {
  const outcome = nodeOutcome(id);
  if (outcome.status !== 'completed') {
    throw new Error(`the generated node pack ${id} is not a completed case`);
  }
  return outcome;
};

/** One typed finished event over the exact fixture object the test holds. */
const finishedWith = (fixture: Extract<Outcome<NodeStatus>, { status: 'completed' }>): OpEvent => ({
  kind: 'finished',
  outcome: fixture,
});

/** The typed progress metadata event the store builds its view from. */
const progress = (done: number, total: number | null, unit: string): OpEvent => ({
  kind: 'progress',
  done,
  total,
  unit,
});

interface Deferred<T> {
  readonly promise: Promise<T>;
  readonly resolve: (value: T) => void;
  readonly reject: (reason: unknown) => void;
}

const deferred = <T>(): Deferred<T> => {
  let resolve!: (value: T) => void;
  let reject!: (reason: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
};

interface FakeStoreHarness {
  readonly store: NodeInspectionOperationsStore;
  /** Give the store a view and publish it, as the store would to every listener. */
  readonly publishTo: (opId: OpId, view: OpView) => void;
  readonly attachCalls: readonly OpId[];
  /** The attach releaser's calls, in order — exactly the owned attach's detach. */
  readonly detachCalls: readonly OpId[];
  /** How often the global listener was removed (the owned watcher's release). */
  readonly unlistenCalls: number;
  /** Replace the attach behavior; the bookkeeping stays. */
  setAttach(given: (opId: OpId) => () => void): void;
  /** Replace the watch behavior for a throw-on-setup variant. */
  setWatch(given: (listener: () => void) => () => void): void;
}

const makeFakeStore = (): FakeStoreHarness => {
  const listeners: Array<() => void> = [];
  const snapshot = new Map<OpId, OpView>();
  const attachCalls: OpId[] = [];
  const detachCalls: OpId[] = [];
  let unlistenCalls = 0;
  let attach = (opId: OpId): (() => void) => {
    attachCalls.push(opId);
    return () => {
      detachCalls.push(opId);
    };
  };
  let watch = (listener: () => void): (() => void) => {
    listeners.push(listener);
    return () => {
      const at = listeners.indexOf(listener);
      if (at !== -1) listeners.splice(at, 1);
      unlistenCalls += 1;
    };
  };
  const store: NodeInspectionOperationsStore = {
    watchOperations: (listener) => watch(listener),
    operationsSnapshot: () => snapshot,
    attach: (opId) => attach(opId),
    cancel: () => Promise.resolve(),
    discard: () => Promise.resolve(),
  };
  return {
    store,
    attachCalls,
    detachCalls,
    get unlistenCalls() {
      return unlistenCalls;
    },
    publishTo: (opId, view) => {
      snapshot.set(opId, view);
      for (const listener of [...listeners]) listener();
    },
    setAttach: (given) => {
      attach = (opId) => {
        attachCalls.push(opId);
        const releaser = given(opId);
        return () => {
          detachCalls.push(opId);
          releaser();
        };
      };
    },
    setWatch: (given) => {
      watch = given;
    },
  };
};

/** A follow observer's deliveries. */
const observer = (): {
  readonly onView: (view: OpView) => void;
  readonly seen: readonly OpView[];
} => {
  const seen: OpView[] = [];
  return { seen, onView: (view) => seen.push(view) };
};

interface RealDriver {
  readonly ctrl: NodeInspectionController;
  /** The adapter's own port, for direct follow tests. */
  readonly port: NodeInspectionAdapterPort;
  readonly callsOf: (cmd: string) => readonly {
    readonly cmd: string;
    readonly args: Record<string, unknown>;
  }[];
  readonly answer: (cmd: string, value: unknown) => void;
  readonly newOperation: (events: readonly OpEvent[]) => OpId;
  readonly failures: readonly NodeInspectionCleanupFailure[];
  readonly starts: readonly string[];
  readonly target: string;
  /** Queue each start's answer: the drivers' starts answer one per call, first queued first. */
  setStart(give: () => Promise<OpId>): void;
}

/** Only the follow surface the direct tests ask of the driver's port. */
interface NodeInspectionAdapterPort {
  readonly follow: (opId: OpId, onView: (view: OpView) => void) => () => void;
}

const makeRealDriver = (target = 'node-target'): RealDriver => {
  const h = installHarness();
  const failures: NodeInspectionCleanupFailure[] = [];
  const starts: string[] = [];
  let give: () => Promise<OpId> = () =>
    Promise.reject(new Error('this test did not provide a start'));
  const port = createNodeInspectionPort({
    start: (calledTarget) => {
      starts.push(calledTarget);
      return give();
    },
    errorOf: uiErrorOf,
    onCleanupError: (failure) => {
      failures.push(failure);
    },
  });
  return {
    ctrl: createNodeInspectionController({ target, port, now: () => 1_700_000_000 }),
    port,
    callsOf: (cmd) => h.of(cmd),
    answer: (cmd, value) => {
      h.answer(cmd, value);
    },
    newOperation: (events) => h.newOperation(events),
    failures,
    starts,
    target,
    setStart: (given) => {
      give = given;
    },
  };
};

/** The id the run's follow asked the store to follow, as the subscription call names it. */
const followedId = (d: RealDriver): OpId => {
  const call = d.callsOf('op_subscribe').at(0);
  if (call === undefined) throw new Error('the run was never followed through the store');
  if (typeof call.args.opId !== 'number') throw new Error('a malformed subscription call');
  return call.args.opId;
};

/** The recorded op_ids of one mock command, as numbers. */
const idsOf = (d: RealDriver, cmd: string): OpId[] =>
  d.callsOf(cmd).map((call) => {
    if (typeof call.args.opId !== 'number') throw new Error(`a malformed ${cmd} call`);
    return call.args.opId;
  });

afterEach(async () => {
  await settleIpc();
  resetOperations();
  clearMocks();
});

describe('createNodeInspectionPort over the real canonical store (inert Tauri mock)', () => {
  test('construction is inert: nothing starts, follows, subscribes, cancels or discards', async () => {
    const d = makeRealDriver();
    expect(idsOf(d, 'op_subscribe')).toEqual([]);
    expect(idsOf(d, 'op_cancel')).toEqual([]);
    expect(idsOf(d, 'op_discard')).toEqual([]);
    await settleIpc();
    d.ctrl.dispose();
    expect(d.failures).toEqual([]);
    await settleIpc();
    expect(idsOf(d, 'op_subscribe')).toEqual([]);
    expect(idsOf(d, 'op_cancel')).toEqual([]);
    expect(idsOf(d, 'op_discard')).toEqual([]);
  });

  test('a refused start is the honest failed phase over the real errorOf conversion', async () => {
    const d = makeRealDriver();
    const refusal = new Error('the host refused the node read');
    d.setStart(() => Promise.reject(refusal));
    d.ctrl.open();
    await settleIpc();
    expect(d.starts).toEqual([d.target]);
    expect(idsOf(d, 'op_subscribe')).toEqual([]);
    const phase = d.ctrl.snapshot().inspection.phase;
    expect(phase.kind).toBe('failed');
    if (phase.kind === 'failed') {
      expect(phase.id).toBeNull();
      expect(phase.error.message).toBe(refusal.message);
      expect(phase.error.code).toBeNull();
    }
    expect(idsOf(d, 'op_cancel')).toEqual([]);
  });

  test('the injected start is the only start: exact target, exact id, replayed metadata', async () => {
    const d = makeRealDriver('srv-7');
    const opId = d.newOperation([stage(1, 2, 'Reading the node'), progress(4, null, 'checks')]);
    d.setStart(() => Promise.resolve(opId));
    d.ctrl.open();
    await settleIpc();
    expect(d.starts).toEqual(['srv-7']);
    expect(idsOf(d, 'op_subscribe')).toEqual([opId]);
    expect(d.ctrl.snapshot().inspection.phase).toEqual({
      kind: 'running',
      id: opId,
      stage: { index: 1, total: 2, title: 'Reading the node' },
      progress: { done: 4, total: null, unit: 'checks' },
    });
  });

  for (const fixtureId of NODE_IDS) {
    test(`the genuine ${fixtureId} end is carried as its exact self, stamped once`, async () => {
      const d = makeRealDriver();
      const fixture = completedNodeFixture(fixtureId);
      const opId = d.newOperation([finishedWith(fixture)]);
      d.setStart(() => Promise.resolve(opId));
      d.ctrl.open();
      await settleIpc();
      expect(d.starts).toEqual([d.target]);
      const view = d.ctrl.snapshot().inspection;
      expect(view.phase).toEqual({ kind: 'settled', id: opId });
      const completed = view.lastCompleted;
      if (completed === null) throw new Error('the completed result never arrived');
      expect(completed.outcome).toBe(fixture);
      expect(completed.at).toBe(1_700_000_000);
    });
  }

  test('a cancelled event goes through the store untouched as the cancelled phase', async () => {
    const d = makeRealDriver();
    const opId = d.newOperation([cancelled()]);
    d.setStart(() => Promise.resolve(opId));
    d.ctrl.open();
    await settleIpc();
    expect(d.ctrl.snapshot().inspection.phase).toEqual({ kind: 'cancelled', id: opId });
    expect(d.ctrl.snapshot().inspection.lastCompleted).toBeNull();
    expect(d.failures).toEqual([]);
  });

  test('a failed event keeps the store error as its own, with no conversion of its own', async () => {
    const d = makeRealDriver();
    const failure = uiError('NODE_STATUS_FAILED', 'the node status failed');
    const opId = d.newOperation([failed(failure)]);
    d.setStart(() => Promise.resolve(opId));
    d.ctrl.open();
    await settleIpc();
    const phase = d.ctrl.snapshot().inspection.phase;
    expect(phase.kind).toBe('failed');
    if (phase.kind === 'failed') {
      expect(phase.id).toBe(opId);
      expect(phase.error).toBe(failure);
    }
    expect(d.failures).toEqual([]);
  });

  test('a refused subscribe is the store attachError as the failed phase, released and cancelled once', async () => {
    const d = makeRealDriver();
    const refusal = uiError('SUBSCRIBE_REFUSED', 'following could not be set up');
    d.answer('op_subscribe', () => Promise.reject(refusal));
    const opId = d.newOperation([]);
    d.setStart(() => Promise.resolve(opId));
    d.ctrl.open();
    await settleIpc();
    const phase = d.ctrl.snapshot().inspection.phase;
    expect(phase.kind).toBe('failed');
    if (phase.kind === 'failed') {
      expect(phase.id).toBe(opId);
      expect(phase.error).toBe(refusal);
    }
    expect(idsOf(d, 'op_cancel')).toEqual([opId]);
    expect(idsOf(d, 'op_unsubscribe')).toEqual([]);
    expect(d.failures).toEqual([]); // the cancel itself was accepted by the mock
  });

  test('the replay may answer late: the current view is not lost, then the end settles', async () => {
    const d = makeRealDriver();
    const gated = deferred<Subscribed>();
    d.answer('op_subscribe', () => gated.promise);
    const opId = d.newOperation([stage(2, 3, 'Delayed replay')]);
    d.setStart(() => Promise.resolve(opId));
    d.ctrl.open();
    await settleIpc();
    expect(d.ctrl.snapshot().inspection.phase).toEqual({
      kind: 'running',
      id: opId,
      stage: null,
      progress: null,
    });
    const fixture = completedNodeFixture('node-active-full');
    gated.resolve({
      subscription: 1,
      replay: [stage(2, 3, 'Delayed replay'), finishedWith(fixture)],
    });
    await settleIpc();
    const view = d.ctrl.snapshot().inspection;
    expect(view.phase).toEqual({ kind: 'settled', id: opId });
    const completed = view.lastCompleted;
    if (completed === null) throw new Error('the late replay never settled the run');
    expect(completed.outcome).toBe(fixture);
  });

  test('a refused cancel on dispose is the sink fact alone, with no unhandled rejection', async () => {
    const d = makeRealDriver();
    const refusal = uiError('CANCEL_REFUSED', 'the cancel request was refused');
    d.answer('op_cancel', () => Promise.reject(refusal));
    const opId = d.newOperation([]);
    d.setStart(() => Promise.resolve(opId));
    d.ctrl.open();
    await settleIpc();
    expect(followedId(d)).toBe(opId);
    d.ctrl.dispose();
    await settleIpc();
    expect(d.failures.length).toBe(1);
    const first = d.failures.at(0);
    if (first === undefined) throw new Error('the sink never heard the refusal');
    expect(first.kind).toBe('cancel');
    expect(first.opId).toBe(opId);
    expect(first.reason instanceof IpcError).toBe(true);
    if (first.reason instanceof IpcError) expect(first.reason.error).toBe(refusal);
    // The owned attach was told Rust, and the disposed view stays empty.
    expect(idsOf(d, 'op_unsubscribe')).toEqual([opId]);
    expect(d.ctrl.snapshot().inspection).toEqual({
      target: d.target,
      phase: { kind: 'idle' },
      lastCompleted: null,
    });
  });

  test('a refused discard after an ended run is observed once; the next run still starts', async () => {
    const d = makeRealDriver();
    const firstId = d.newOperation([finishedWith(completedNodeFixture('node-no-address'))]);
    d.setStart(() => Promise.resolve(firstId));
    d.ctrl.open();
    await settleIpc();
    d.answer('op_discard', () => Promise.reject(uiError('DISCARD_REFUSED', 'refused discard')));
    const secondId = d.newOperation([stage(1, 2, 'The next read')]);
    d.setStart(() => Promise.resolve(secondId));
    d.ctrl.refresh();
    await settleIpc();
    expect(d.failures.length).toBe(1);
    const first = d.failures.at(0);
    if (first === undefined) throw new Error('the sink never heard the refused discard');
    expect(first.kind).toBe('discard');
    expect(first.opId).toBe(firstId);
    expect(first.reason instanceof IpcError).toBe(true);
    expect(idsOf(d, 'op_subscribe')).toEqual([firstId, secondId]);
  });

  test('a pending start answered after dispose: the late id is cancelled and discarded, never followed', async () => {
    const d = makeRealDriver();
    const gated = deferred<OpId>();
    d.setStart(() => gated.promise);
    d.ctrl.open();
    d.ctrl.dispose();
    const lateId = d.newOperation([]);
    gated.resolve(lateId);
    await settleIpc();
    expect(idsOf(d, 'op_subscribe')).toEqual([]);
    // The late id: one cancel asked, and one beside-attempt at the discard the store may accept.
    expect(idsOf(d, 'op_cancel')).toEqual([lateId]);
    expect(idsOf(d, 'op_discard')).toEqual([lateId]);
    expect(d.failures).toEqual([]); // both accepted by the mock, so the sink stays empty
    expect(d.ctrl.snapshot().inspection).toEqual({
      target: d.target,
      phase: { kind: 'idle' },
      lastCompleted: null,
    });
  });

  test('a pending start refused after dispose asks nothing and restores nothing', async () => {
    const d = makeRealDriver();
    const gated = deferred<OpId>();
    d.setStart(() => gated.promise);
    d.ctrl.open();
    d.ctrl.dispose();
    gated.reject(uiError('START_REFUSED', 'the start was refused'));
    await settleIpc();
    expect(d.starts).toEqual([d.target]);
    expect(idsOf(d, 'op_subscribe')).toEqual([]);
    expect(idsOf(d, 'op_cancel')).toEqual([]);
    expect(idsOf(d, 'op_discard')).toEqual([]);
    expect(d.failures).toEqual([]);
    expect(d.ctrl.snapshot().inspection).toEqual({
      target: d.target,
      phase: { kind: 'idle' },
      lastCompleted: null,
    });
  });

  test('one canonical subscription serves two follows; one release never detaches the other', async () => {
    const d = makeRealDriver();
    const opId = d.newOperation([]);
    const a = observer();
    const b = observer();
    const releaseA = d.port.follow(opId, a.onView);
    const releaseB = d.port.follow(opId, b.onView);
    await settleIpc();
    // One entry, one subscription, however many followers: no double line to Rust. Each
    // follower sees exactly the objects the store published — the pre-replay frame, then the
    // replayed one — with no duplicated reference in either.
    expect(idsOf(d, 'op_subscribe')).toEqual([opId]);
    for (const seen of [a.seen, b.seen]) {
      expect(seen.every((view, at) => at === 0 || view !== seen[at - 1])).toBe(true);
    }
    expect(a.seen.at(0)).toBe(b.seen.at(0)); // the same published frame, shared by both
    expect(a.seen.at(-1)).toBe(b.seen.at(-1));
    releaseA();
    expect(idsOf(d, 'op_unsubscribe')).toEqual([]); // the other follower keeps it
    releaseB();
    expect(idsOf(d, 'op_unsubscribe')).toEqual([opId]);
  });

  test('an unrelated operation publishes without re-delivering the unchanged view', async () => {
    const d = makeRealDriver();
    const opId = d.newOperation([]);
    const otherId = d.newOperation([]);
    const a = observer();
    const otherSeen = observer();
    const releaseA = d.port.follow(opId, a.onView);
    await settleIpc();
    const releaseOther = d.port.follow(otherId, otherSeen.onView);
    await settleIpc();
    // Whatever the replays delivered, the baseline is: every fetched frame concerns its own id.
    expect(a.seen.every((view) => view.opId === opId)).toBe(true);
    expect(otherSeen.seen.every((view) => view.opId === otherId)).toBe(true);
    // The unrelated follower's own release: a store-wide publish, but only that entry's views.
    const beforeRelease = a.seen.length;
    releaseOther();
    expect(a.seen.length).toBe(beforeRelease);
    releaseA();
  });
});

describe('createNodeInspectionPort race and setup-failure edgecases over a same-shape store fake', () => {
  const makePort = (store: NodeInspectionOperationsStore) =>
    createNodeInspectionPort({
      start: () => Promise.reject(new Error('never started by a fake-store test')),
      errorOf: uiErrorOf,
      onCleanupError: () => {},
      store,
    });

  test('the release drops both owned resources exactly once; a late store callback is ignored', () => {
    const fake = makeFakeStore();
    const opId = 7;
    const seen = observer();
    const release = makePort(fake.store).follow(opId, seen.onView);
    fake.publishTo(opId, bareView(opId));
    expect(seen.seen.length).toBe(1);
    release();
    release();
    expect(fake.detachCalls).toEqual([opId]);
    expect(fake.unlistenCalls).toBe(1);
    // A late callback a stale publish loop still held: the follow is deaf, whatever it carries.
    fake.publishTo(opId, { ...bareView(opId), live: true });
    expect(seen.seen.length).toBe(1);
  });

  test('the store detach publishes synchronously first: the reset view is not resurrected', () => {
    const fake = makeFakeStore();
    const opId = 5;
    const seen = observer();
    fake.setAttach((id) => {
      return () => {
        // Exactly what the canonical store's releaser does: forget live, then publish —
        // as a fresh object, before the adapter's release bookkeeping finishes.
        fake.publishTo(id, bareView(id));
      };
    });
    // The view the follow owns before its release republishes a reset view over it.
    const held = bareView(opId);
    fake.publishTo(opId, held);
    const release = makePort(fake.store).follow(opId, seen.onView);
    expect(seen.seen).toEqual([held]);
    release();
    expect(seen.seen).toEqual([held]); // the synchronously republished reset never speaks again
    expect(fake.detachCalls).toEqual([opId]);
    expect(fake.unlistenCalls).toBe(1);
  });

  test('a throwing watch leaves attach unacquired; a throwing attach unlistens and rethrows', () => {
    const watchBoom = new Error('the store watch is gone');
    const refusing = makeFakeStore();
    refusing.setWatch(() => {
      throw watchBoom;
    });
    let caught: unknown = null;
    try {
      makePort(refusing.store).follow(9, observer().onView);
    } catch (reason) {
      caught = reason;
    }
    expect(caught).toBe(watchBoom);
    expect(refusing.attachCalls).toEqual([]);

    const attachBoom = new Error('the store attach is gone');
    const refusingAttach = makeFakeStore();
    refusingAttach.setAttach(() => {
      throw attachBoom;
    });
    caught = null;
    try {
      makePort(refusingAttach.store).follow(11, observer().onView);
    } catch (reason) {
      caught = reason;
    }
    expect(caught).toBe(attachBoom);
    // The adapter asked the store once before the rethrow; the store refused what it had
    // (its bookkeeping records the attempt, nothing was released through it).
    expect(refusingAttach.attachCalls).toEqual([11]);
    expect(refusingAttach.unlistenCalls).toBe(1);
    expect(refusingAttach.detachCalls).toEqual([]);
  });

  test('a throwing setup delivery cleans the watcher and the attach before the throw leaves', () => {
    const fake = makeFakeStore();
    const opId = 13;
    const boom = new Error('the third-party listener threw on setup');
    // A current view exists: the setup delivery after attach is the one that throws.
    fake.publishTo(opId, bareView(opId));
    let called = 0;
    let caught: unknown = null;
    try {
      makePort(fake.store).follow(opId, () => {
        called += 1;
        throw boom;
      });
    } catch (reason) {
      caught = reason;
    }
    expect(caught).toBe(boom);
    expect(called).toBe(1);
    expect(fake.detachCalls).toEqual([opId]);
    expect(fake.unlistenCalls).toBe(1);
  });

  test('a malformed map key is rejected, and an unchanged reference never delivers twice', () => {
    const fake = makeFakeStore();
    const opId = 17;
    const seen = observer();
    makePort(fake.store).follow(opId, seen.onView);
    // A view speaking under this id's key for ANOTHER id: nobody's fact here.
    fake.publishTo(opId, bareView(opId + 100));
    expect(seen.seen).toEqual([]);
    // An unrelated operation's publish changes nothing for this follow.
    fake.publishTo(opId + 1, bareView(opId + 1));
    expect(seen.seen).toEqual([]);
    // The honest view under the right key: delivered once; re-publishing the same object is not
    // a second delivery.
    const honest = bareView(opId);
    fake.publishTo(opId, honest);
    expect(seen.seen).toEqual([honest]);
    fake.publishTo(opId, honest);
    expect(seen.seen).toEqual([honest]);
  });
});
