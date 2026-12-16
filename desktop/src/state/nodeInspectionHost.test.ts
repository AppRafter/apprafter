// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The host's tests. Every lifetime here is a REAL scope from ipc/lifecycle.ts — plain
// newScope handles, a child under a parent, and the session's own scope with sessionLocked —
// extended by a typed wrapper that only counts the host's one onGone registration and its
// unregister calls, never by a scope fake. The port is the same typed local fake over the
// actual OpView shape as the controller's tests; the positive facts are the genuine generated
// node fixtures through their resolving selector. One integration case runs the ACTUAL WI-679
// adapter over the canonical operations store with the inert Tauri mock harness and a genuine
// finished fixture, to prove the whole composition. Every wait is an event the test drives —
// never a timer (GOTCHA-332) — and every cleanup refusal is observed through the mandatory
// sink. Nothing here claims native activation or a Shell wiring: this host has no React, and
// hiding a page is no method at all.

import { afterEach, describe, expect, test } from 'bun:test';
import { clearMocks } from '@tauri-apps/api/mocks';
import { uiErrorOf } from '../ipc/api';
import type { NodeStatus } from '../ipc/generated/NodeStatus';
import type { OpEvent } from '../ipc/generated/OpEvent';
import type { OpId } from '../ipc/generated/OpId';
import type { Outcome } from '../ipc/generated/Outcome';
import type { UiError } from '../ipc/generated/UiError';
import { newScope, type Scope, sessionLocked, sessionScope } from '../ipc/lifecycle';
import { type NodeFixtureId, nodeOutcome } from '../ipc/mock/d5-fixtures';
import { type OpView, resetOperations } from '../ipc/operations';
import { installHarness } from '../test/ipc';
import { settleIpc } from '../test/settle';
import type {
  NodeInspectionCleanupFailure,
  NodeInspectionPort,
  NodeInspectionSnapshot,
} from './nodeInspection';
import { createNodeInspectionHost } from './nodeInspectionHost';
import { createNodeInspectionPort } from './nodeInspectionOperations';

/** A real scope whose host-visible registration activity is counted, nothing more. */
interface CountedScope {
  readonly scope: Scope;
  /** How often onGone was registered (the host registers exactly once). */
  readonly registrations: () => number;
  /** How often the returned unregister handle was called (the host calls it exactly once). */
  readonly released: () => number;
}

const counted = (base: Scope): CountedScope => {
  let registrations = 0;
  let released = 0;
  return {
    scope: {
      gone: () => base.gone(),
      onGone: (onEnd) => {
        registrations += 1;
        const off = base.onGone(onEnd);
        return () => {
          released += 1;
          off();
        };
      },
    },
    registrations: () => registrations,
    released: () => released,
  };
};

/** A completed node fixture as the generated pack stores it, narrowed at runtime. */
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

const uiError = (message: string): UiError => ({
  code: 'test-only',
  message,
  help: null,
  causes: [],
  fields: {},
});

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

/** The controlled start whose answer is an event the test decides. */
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

/** The next operation id, as the wire's own bare number; ids are unique per test run. */
let nextOpId: OpId = 1;

const followedId = (calls: readonly OpId[], index: number): OpId => {
  const opId = calls.at(index);
  if (opId === undefined) throw new Error('the test expected this run to be followed');
  return opId;
};

/** The ids of of one recorded mock command, as the wire's own numbers. */
const idsOf = (h: ReturnType<typeof installHarness>, cmd: string): OpId[] =>
  h.of(cmd).map((call) => {
    const opId = call.args.opId;
    if (typeof opId !== 'number') throw new Error(`a malformed ${cmd} call`);
    return opId;
  });

interface PortHarness {
  readonly port: NodeInspectionPort;
  readonly startCalls: string[];
  readonly followCalls: OpId[];
  /** The release handles the port answered, in call order (per id). */
  readonly releases: OpId[];
  readonly cancelCalls: OpId[];
  readonly discardCalls: OpId[];
  readonly failures: NodeInspectionCleanupFailure[];
  /** Deliver a view to the still-registered onView of that id, as the store would. */
  readonly deliver: (opId: OpId, view: OpView) => void;
  setStart(behavior: (target: string) => Promise<OpId>): void;
  setCancel(behavior: (opId: OpId) => Promise<void>): void;
  setDiscard(behavior: (opId: OpId) => Promise<void>): void;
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
  const port: NodeInspectionPort = {
    start: (target) => {
      startCalls.push(target);
      return start(target);
    },
    follow: (opId, onView) => {
      followCalls.push(opId);
      followers.set(opId, onView);
      return () => {
        releases.push(opId);
      };
    },
    cancel: (opId) => {
      cancelCalls.push(opId);
      return cancel(opId);
    },
    discard: (opId) => {
      discardCalls.push(opId);
      return discard(opId);
    },
    errorOf: uiErrorOf,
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
      if (onView === undefined) throw new Error('the test delivered to an unfollowed id');
      onView(view);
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
  };
};

/** Drain the resolved microtasks of one awaited step; a hang fails the test's own expect. */
const settle = async (): Promise<void> => {
  for (let i = 0; i < 50; i += 1) await Promise.resolve();
};

/** The empty idle view the host's snapshot resets to, as the controller defines it. */
const emptySnapshot = (target: string): NodeInspectionSnapshot => ({
  starting: false,
  inspection: { target, phase: { kind: 'idle' }, lastCompleted: null },
});

describe('NodeInspectionHost: one controller behind one real scope, dormant until open', () => {
  test('the constructor is inert; the first open starts once and later opens never again', async () => {
    const wired = counted(newScope(null).scope);
    const port = makePort();
    const host = createNodeInspectionHost({
      scope: wired.scope,
      target: 'target-a',
      port: port.port,
      now: () => 1_700_000_000_000,
    });
    await settle();
    expect(port.startCalls).toEqual([]);
    expect(wired.registrations()).toBe(1); // the single, real scope listener
    // No hide method, no poll method, no raw controller: the surface is exactly the five.
    expect(Object.keys(host).sort()).toEqual([
      'dispose',
      'open',
      'refresh',
      'snapshot',
      'subscribe',
    ]);
    host.open();
    await settle();
    expect(port.startCalls).toEqual(['target-a']);
    const opId = followedId(port.followCalls, 0);
    host.open();
    host.open();
    await settle();
    expect(port.startCalls).toEqual(['target-a']);
    expect(port.followCalls).toEqual([opId]);
    expect(port.cancelCalls).toEqual([]);
  });

  test('refresh before the first open does nothing; refresh while pending never overlaps', async () => {
    const port = makePort();
    const host = createNodeInspectionHost({
      scope: newScope(null).scope,
      target: 'target-a',
      port: port.port,
      now: () => 1,
    });
    host.refresh(); // before the first open: nothing at all
    await settle();
    expect(port.startCalls).toEqual([]);
    const started = gate();
    port.setStart(() => started.promise);
    host.open();
    expect(host.snapshot().starting).toBe(true);
    host.refresh(); // while pending: no second start, no publish
    const pending = host.snapshot();
    expect(pending).not.toBeNull(); // referenced before the answer, then the answer arrives
    started.resolve(90);
    await settle();
    expect(port.startCalls).toEqual(['target-a']);
    expect(port.followCalls).toEqual([90]);
    expect(host.snapshot()).not.toBe(pending); // the id answered: one real update
    expect(host.snapshot().starting).toBe(false);
  });

  test('the snapshot object stands stable between real updates; subscribe releases once', async () => {
    const port = makePort();
    const host = createNodeInspectionHost({
      scope: newScope(null).scope,
      target: 'target-a',
      port: port.port,
      now: () => 1,
    });
    const before = host.snapshot();
    host.refresh(); // no publish before open: the same object stands
    expect(host.snapshot()).toBe(before);
    host.open();
    await settle();
    const running = host.snapshot();
    expect(running).not.toBe(before);
    const seen: NodeInspectionSnapshot[] = [];
    const off = host.subscribe(() => seen.push(host.snapshot()));
    const opId = followedId(port.followCalls, 0);
    port.deliver(opId, opView(opId, { stage: { index: 1, total: 2, title: 'Reading the node' } }));
    off();
    port.deliver(opId, opView(opId, { stage: { index: 2, total: 2, title: 'Later' } }));
    expect(seen.length).toBe(1); // the released listener hears nothing more
    expect(host.snapshot().inspection.phase).toEqual({
      kind: 'running',
      id: opId,
      stage: { index: 2, total: 2, title: 'Later' },
      progress: null,
    });
  });
});

describe('NodeInspectionHost: the genuine fixtures land through the host as their exact selves', () => {
  for (const fixtureId of [
    'node-active-full',
    'node-api-active-ssh-unavailable',
    'node-kube-unavailable-ssh-active',
    'node-no-address',
  ] as const) {
    test(`the genuine ${fixtureId} outcome is the same object, stamped once at the host's clock`, async () => {
      const port = makePort();
      let time = 1_700_000_000_000;
      const host = createNodeInspectionHost({
        scope: newScope(null).scope,
        target: 'target-a',
        port: port.port,
        now: () => time,
      });
      host.open();
      await settle();
      const opId = followedId(port.followCalls, 0);
      const fixture = completedNodeFixture(fixtureId);
      port.deliver(opId, opView(opId, { end: { state: 'finished', outcome: fixture } }));
      const view = host.snapshot().inspection;
      expect(view.phase).toEqual({ kind: 'settled', id: opId });
      const completed = view.lastCompleted;
      if (completed === null) throw new Error('the completed result never arrived');
      expect(completed.outcome).toBe(fixture); // identity: never a clone or rebuild
      time += 5_000;
      const held = completed;
      // An explicit refresh keeps the previous result through the next run; hiding the page
      // (no call at all) changes nothing either, and the receipt time is never recomputed.
      host.refresh();
      await settle();
      expect(host.snapshot().inspection.lastCompleted).toBe(held);
      expect(host.snapshot().inspection.lastCompleted?.at).toBe(1_700_000_000_000);
    });
  }
});

describe('NodeInspectionHost: a scope gone before the host exists is a forever-inert lifetime', () => {
  test('an ended plain scope hosts no start, no refresh, no subscription, ever', async () => {
    const port = makePort();
    const handle = newScope(null);
    handle.end();
    const host = createNodeInspectionHost({
      scope: handle.scope,
      target: 'target-a',
      port: port.port,
      now: () => 1,
    });
    expect(port.startCalls).toEqual([]);
    await settle();
    expect(host.snapshot()).toEqual(emptySnapshot('target-a'));
    host.open();
    host.refresh();
    await settle();
    expect(port.startCalls).toEqual([]);
    expect(port.followCalls).toEqual([]);
    const late = host.subscribe(() => {});
    late();
    expect(port.failures).toEqual([]);
  });

  test('a parent gone before construction ends the child scope at once: the same inert host', async () => {
    const port = makePort();
    const parent = newScope(null);
    parent.end();
    const host = createNodeInspectionHost({
      scope: newScope(parent.scope).scope,
      target: 'target-b',
      port: port.port,
      now: () => 1,
    });
    host.open();
    await settle();
    expect(port.startCalls).toEqual([]);
    expect(host.snapshot()).toEqual(emptySnapshot('target-b'));
  });

  test('the registration on an ended scope fired before its handle returned: disposal stays exactly once', () => {
    const base = newScope(null);
    base.end();
    const wired = counted(base.scope);
    const port = makePort();
    // Registration runs the end synchronously; the host is born disposed and must not
    // double-dispose the controller through the returned handle window.
    const host = createNodeInspectionHost({
      scope: wired.scope,
      target: 'target-a',
      port: port.port,
      now: () => 1,
    });
    expect(wired.registrations()).toBe(1);
    host.dispose(); // explicit, after the fired registration: nothing may run twice
    host.dispose();
    expect(wired.released()).toBe(0); // the handle was answered by an already-ended scope
    expect(port.startCalls).toEqual([]);
    expect(port.failures).toEqual([]);
    expect(host.snapshot()).toEqual(emptySnapshot('target-a'));
  });
});

describe('NodeInspectionHost: the tab scope end is the host dispose, synchronously', () => {
  test('an end while a start waits drops before end() returns; the late id is cancelled once and its discard attempt is the sink fact', async () => {
    const port = makePort();
    const handle = newScope(null);
    const host = createNodeInspectionHost({
      scope: handle.scope,
      target: 'target-a',
      port: port.port,
      now: () => 1,
    });
    const started = gate();
    const lateId = nextOpId;
    port.setStart(() => started.promise);
    host.open();
    expect(host.snapshot().starting).toBe(true);
    const refusal = uiError('the store has not ended this operation');
    port.setDiscard(() => Promise.reject(refusal));
    handle.end(); // the scope's end, as the Shell's tab removal does it
    // Synchronous, before any await or any promise resolution: nothing sensitive stays.
    expect(host.snapshot()).toEqual(emptySnapshot('target-a'));
    started.resolve(lateId);
    await settle();
    expect(port.followCalls).toEqual([]); // the late id is never followed
    expect(port.cancelCalls).toEqual([lateId]);
    expect(port.discardCalls).toEqual([lateId]);
    expect(port.failures).toEqual([{ kind: 'discard', opId: lateId, reason: refusal }]);
    host.open(); // a disposed lifetime never restarts
    host.refresh();
    await settle();
    expect(port.startCalls).toEqual(['target-a']);
    expect(host.snapshot()).toEqual(emptySnapshot('target-a'));
  });

  test('an end while a start waits: a late refused start restores nothing and asks nothing', async () => {
    const port = makePort();
    const handle = newScope(null);
    const host = createNodeInspectionHost({
      scope: handle.scope,
      target: 'target-a',
      port: port.port,
      now: () => 1,
    });
    const started = gate();
    port.setStart(() => started.promise);
    host.open();
    handle.end();
    started.reject(uiError('the start was refused'));
    await settle();
    expect(port.followCalls).toEqual([]);
    expect(port.cancelCalls).toEqual([]);
    expect(port.discardCalls).toEqual([]);
    expect(port.failures).toEqual([]);
    expect(host.snapshot()).toEqual(emptySnapshot('target-a'));
  });

  test('an end while running drops synchronously before end() returns and releases the owned follow once', async () => {
    const port = makePort();
    const handle = newScope(null);
    const host = createNodeInspectionHost({
      scope: handle.scope,
      target: 'target-a',
      port: port.port,
      now: () => 1,
    });
    host.open();
    await settle();
    const opId = followedId(port.followCalls, 0);
    port.deliver(opId, opView(opId, { stage: { index: 1, total: 2, title: 'Reading the node' } }));
    expect(port.releases).toEqual([]);
    handle.end();
    // All of it is synchronous: drop, reset, release, and the running op's cancel asked once.
    expect(host.snapshot()).toEqual(emptySnapshot('target-a'));
    expect(port.releases).toEqual([opId]);
    expect(port.cancelCalls).toEqual([opId]);
    await settle();
    // The old generation's late terminal, and any wrong-id event, cannot restore anything.
    port.deliver(
      opId,
      opView(opId, {
        end: { state: 'finished', outcome: completedNodeFixture('node-active-full') },
      }),
    );
    port.deliver(
      opId,
      opView(opId + 50, {
        end: { state: 'finished', outcome: completedNodeFixture('node-no-address') },
      }),
    );
    expect(host.snapshot()).toEqual(emptySnapshot('target-a'));
    expect(host.snapshot().inspection.lastCompleted).toBeNull();
  });

  test('an end while running with a refused cancel: the refusal is the sink fact alone, nothing repopulates', async () => {
    const port = makePort();
    const handle = newScope(null);
    const host = createNodeInspectionHost({
      scope: handle.scope,
      target: 'target-a',
      port: port.port,
      now: () => 1,
    });
    host.open();
    await settle();
    const opId = followedId(port.followCalls, 0);
    const refusal = uiError('the cancel request was refused');
    port.setCancel(() => Promise.reject(refusal));
    handle.end();
    expect(host.snapshot()).toEqual(emptySnapshot('target-a'));
    await settle();
    expect(port.failures).toEqual([{ kind: 'cancel', opId, reason: refusal }]);
    expect(host.snapshot().inspection.lastCompleted).toBeNull();
    expect(port.discardCalls).toEqual([]);
  });

  test('an end after a completed run discards the ended operation and asks no cancel', async () => {
    const port = makePort();
    const handle = newScope(null);
    const host = createNodeInspectionHost({
      scope: handle.scope,
      target: 'target-a',
      port: port.port,
      now: () => 1,
    });
    host.open();
    await settle();
    const opId = followedId(port.followCalls, 0);
    port.deliver(
      opId,
      opView(opId, {
        end: { state: 'finished', outcome: completedNodeFixture('node-active-full') },
      }),
    );
    expect(host.snapshot().inspection.phase).toEqual({ kind: 'settled', id: opId });
    handle.end();
    expect(host.snapshot()).toEqual(emptySnapshot('target-a'));
    expect(port.discardCalls).toEqual([opId]); // the store saw the end: discard only
    expect(port.cancelCalls).toEqual([]);
  });
});

describe('NodeInspectionHost: explicit dispose, nested scopes and the lock teardown', () => {
  test('a manual dispose detaches its scope registration exactly once; the scope end afterwards has no extra effect', () => {
    const handle = newScope(null);
    const wired = counted(handle.scope);
    const port = makePort();
    const host = createNodeInspectionHost({
      scope: wired.scope,
      target: 'target-a',
      port: port.port,
      now: () => 1,
    });
    host.open();
    host.dispose();
    expect(host.snapshot()).toEqual(emptySnapshot('target-a'));
    host.dispose(); // idempotent: the unregister ran exactly once in total
    expect(wired.registrations()).toBe(1);
    expect(wired.released()).toBe(1);
    handle.end(); // the scope ends later: the host is no longer registered
    expect(wired.released()).toBe(1);
    expect(host.snapshot()).toEqual(emptySnapshot('target-a'));
    expect(port.failures).toEqual([]);
  });

  test('a child host under a parent: the child scope end drops it; the parent end afterwards changes nothing more', async () => {
    const parentBase = newScope(null);
    const childWired = counted(parentBase.scope);
    const childHandle = newScope(childWired.scope);
    const childPort = makePort();
    const child = createNodeInspectionHost({
      scope: childHandle.scope,
      target: 'target-b',
      port: childPort.port,
      now: () => 1,
    });
    child.open();
    await settle();
    const opId = followedId(childPort.followCalls, 0);
    childHandle.end(); // the child's own scope: the child host drops
    expect(child.snapshot()).toEqual(emptySnapshot('target-b'));
    expect(childPort.cancelCalls).toEqual([opId]);
    parentBase.end(); // the parent after the child: no further host effect exists
    expect(child.snapshot()).toEqual(emptySnapshot('target-b'));
    expect(childWired.registrations()).toBe(1);
    expect(childPort.failures).toEqual([]);
  });

  test('one parent end drops every host under it: each lifetime shows only its own empty target', async () => {
    const portA = makePort();
    const portB = makePort();
    const parent = newScope(null);
    const child = newScope(parent.scope);
    const a = createNodeInspectionHost({
      scope: parent.scope,
      target: 'target-a',
      port: portA.port,
      now: () => 1,
    });
    const b = createNodeInspectionHost({
      scope: child.scope,
      target: 'target-b',
      port: portB.port,
      now: () => 1,
    });
    a.open();
    b.open();
    await settle();
    const opIdA = followedId(portA.followCalls, 0);
    const opIdB = followedId(portB.followCalls, 0);
    portA.deliver(
      opIdA,
      opView(opIdA, {
        end: { state: 'finished', outcome: completedNodeFixture('node-active-full') },
      }),
    );
    expect(a.snapshot().inspection.phase).toEqual({ kind: 'settled', id: opIdA });
    expect(b.snapshot().inspection.phase.kind).toBe('running');
    parent.end();
    // Synchronous, both at once: each shows its own empty view, never the other's data.
    expect(a.snapshot()).toEqual(emptySnapshot('target-a'));
    expect(b.snapshot()).toEqual(emptySnapshot('target-b'));
    expect(a.snapshot().inspection.lastCompleted).toBeNull();
    await settle();
    // A had a finished run: its dispose discards; B was running: its dispose cancels.
    expect(portA.cancelCalls).toEqual([]);
    expect(portA.discardCalls).toEqual([opIdA]);
    expect(portB.cancelCalls).toEqual([opIdB]);
    expect(portB.discardCalls).toEqual([]);
    expect(portA.startCalls).toEqual(['target-a']);
    expect(portB.startCalls).toEqual(['target-b']);
  });

  test('the lock tears every session host down; the new session starts only through an explicit open', async () => {
    const portA = makePort();
    const portC = makePort();
    const tabScope = newScope(sessionScope());
    const a = createNodeInspectionHost({
      scope: tabScope.scope,
      target: 'target-a',
      port: portA.port,
      now: () => 1,
    });
    a.open();
    await settle();
    const opIdA = followedId(portA.followCalls, 0);
    portA.deliver(
      opIdA,
      opView(opIdA, {
        end: { state: 'finished', outcome: completedNodeFixture('node-active-full') },
      }),
    );
    expect(a.snapshot().inspection.phase).toEqual({ kind: 'settled', id: opIdA });
    sessionLocked(); // the lock: the old session's scopes end, synchronously
    // The old lifetime can never wake again, whatever its controls or events do.
    a.open();
    a.refresh();
    portA.deliver(
      opIdA,
      opView(opIdA, {
        end: { state: 'finished', outcome: completedNodeFixture('node-no-address') },
      }),
    );
    expect(a.snapshot()).toEqual(emptySnapshot('target-a'));
    // Unlock is NOT a reactivation: a fresh host in the new session stays dormant while hidden.
    const newTab = newScope(sessionScope());
    const c = createNodeInspectionHost({
      scope: newTab.scope,
      target: 'target-c',
      port: portC.port,
      now: () => 2,
    });
    await settle();
    expect(portC.startCalls).toEqual([]); // hidden: no auto-open, no poll
    c.open(); // the only start: the caller's explicit first Nodes entry
    await settle();
    expect(portC.startCalls).toEqual(['target-c']);
    expect(portA.startCalls).toEqual(['target-a']); // the old host never started again
  });
});

describe('NodeInspectionHost over the actual adapter and canonical store (inert Tauri mock)', () => {
  afterEach(async () => {
    await settleIpc();
    resetOperations();
    clearMocks();
  });

  test('the composed host starts the injected start once, lands the genuine finished fixture, and the scope end cleans the store', async () => {
    const h = installHarness();
    const fixture = completedNodeFixture('node-active-full');
    const opId = h.newOperation([finishedWith(fixture)]);
    const failures: NodeInspectionCleanupFailure[] = [];
    const starts: string[] = [];
    const port = createNodeInspectionPort({
      start: (target) => {
        starts.push(target);
        return Promise.resolve(opId);
      },
      errorOf: uiErrorOf,
      onCleanupError: (failure) => {
        failures.push(failure);
      },
    });
    const handle = newScope(null);
    const host = createNodeInspectionHost({
      scope: handle.scope,
      target: 'srv-7',
      port,
      now: () => 1_700_000_000,
    });
    await settleIpc();
    expect(h.of('op_subscribe')).toEqual([]); // construction through the real adapter is inert
    host.open();
    await settleIpc();
    expect(starts).toEqual(['srv-7']);
    expect(idsOf(h, 'op_subscribe')).toEqual([opId]);
    const view = host.snapshot().inspection;
    expect(view.phase).toEqual({ kind: 'settled', id: opId });
    const completed = view.lastCompleted;
    if (completed === null) throw new Error('the genuine fixture never landed');
    expect(completed.outcome).toBe(fixture); // the generated pack's own object
    expect(completed.at).toBe(1_700_000_000); // the host's own clock, stamped once
    handle.end(); // the tab's scope end through the whole composed stack
    expect(host.snapshot()).toEqual(emptySnapshot('srv-7')); // the synchronous drop
    await settleIpc();
    expect(idsOf(h, 'op_unsubscribe')).toEqual([opId]);
    expect(idsOf(h, 'op_discard')).toEqual([opId]); // ended: no cancel
    expect(idsOf(h, 'op_cancel')).toEqual([]);
    expect(failures).toEqual([]);
    expect(host.snapshot()).toEqual(emptySnapshot('srv-7'));
  });
});
