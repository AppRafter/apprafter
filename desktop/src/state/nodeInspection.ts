// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The tab-owned node inspection lifetime behind the pure Nodes view (B82): one controller
// instance owns one target's inspection for one unlocked tab lifetime, and nothing here runs
// on its own — the start's transport, the operation's events, the cancel/discard calls, the
// conversion of rejections and the clock are all injected through one narrow port, and the
// factory answers the NodesScreen's `inspection`/`onRefreshInspection` props exactly.
//
// Lifetime: the host opens once on the tab's first Nodes open (an explicit `open()`), the
// user's Refresh runs `refresh()`, and lock/tab-close/target-change ends the lifetime with
// `dispose()` — synchronously, before any cleanup await: the snapshot is reset to an empty
// idle view and the listeners are told, then the owned unsubscribe/cancel/discard run. Hide
// does NOT dispose, and nothing here listens to anything (no timers, no window/lock events,
// no query, no Tauri): the host alone decides when the lifetime ends. Reopening after a lock
// is a fresh instance — old callbacks cannot modify a closed object or a new lifetime.
//
// Runs: an open starts at most one `node status` operation (its `start` answers an OpId; the
// controller then subscribes through `follow` over the existing OpView stream), and a refresh
// retires the ended one (release once; discard if the store saw its end, cancel if it did
// not) before starting the next — never two active operations. While a run is pending or
// running, open and refresh are ignored, so there is no overlap; an open whose start was
// refused is retried only by an explicit refresh, never by another open. Events with a wrong
// OpId, events for a lifetime that closed or was retired, and a terminal the run already saw
// are ignored — a late or stale event cannot resurrect state, restore sensitive data or
// re-stamp a result.
//
// Result: the run's terminal `Outcome<JsonValue>` is what `decodeNodeOutcome` validates, and
// the decoded object is carried as its exact self — never a clone, a rebuild or a
// normalization; local stage, progress, ids are the screen's own metadata. A genuine new
// completed result is stamped with the injected clock exactly once; a cancelled outcome, the
// failed event, a follow break (attachError), a refused start and a refused decode are
// honestly failed/cancelled phases that keep the retained previous result.
//
// Cleanup: native cancel is a request, never proof the operation ended, and discard accepts
// only an ended operation — so a running op is cancelled and not discarded, a refused
// cancel/discard goes to the mandatory sink (never swallowed, never unhandled, never a state
// change), and no verifier of native cleanup is claimed here.

import type { NodeStatus } from '../ipc/generated/NodeStatus';
import type { OpId } from '../ipc/generated/OpId';
import type { Outcome } from '../ipc/generated/Outcome';
import type { UiError } from '../ipc/generated/UiError';
import { decodeNodeOutcome } from '../ipc/nodeOutcome';
import type { OpView } from '../ipc/operations';
import type { NodeInspectionView } from '../screens/nodes/NodesScreen';

/**
 * The operation port the controller runs `node status` through: everything here is the
 * tab's existing machinery handed in — `start` matches `D5Api.opStartNodeStatus(target):
 * Promise<OpId>`, `follow` carries the operations store's actual OpView stream (attach/
 * watchOperations, no new IPC shape), and `cancel`/`discard` are the existing operation
 * calls. `errorOf` is the standard rejection conversion (api.uiErrorOf in integration);
 * a refused cleanup call goes to `onCleanupError` and nowhere else.
 */
export interface NodeInspectionPort {
  /** Start `node status` on one target; the answer is the OpId the run is known by. */
  readonly start: (target: string) => Promise<OpId>;
  /**
   * Follow `opId` and hand each OpView to `onView`; returns the release. The contract
   * allows a synchronous replay: `onView` may run — including an end, a failure or a break
   * — before this call returns, so the release may have to apply to a run that closed
   * during it: the controller then releases it exactly once, right after the return.
   */
  readonly follow: (opId: OpId, onView: (view: OpView) => void) => () => void;
  /** Request the operation's cancellation; a refusal is a request's failure, not a fact. */
  readonly cancel: (opId: OpId) => Promise<void>;
  /** Forget one ended operation; refused for an operation the store has not ended. */
  readonly discard: (opId: OpId) => Promise<void>;
  /** The standard rejection conversion, for an honest failed phase — never a new code. */
  readonly errorOf: (reason: unknown) => UiError;
  /** The required sink for cleanup failures: observe, never swallow, never re-handle. */
  readonly onCleanupError: (failure: NodeInspectionCleanupFailure) => void;
}

/** One refused cleanup call, as the mandatory sink receives it. */
export interface NodeInspectionCleanupFailure {
  readonly kind: 'cancel' | 'discard';
  readonly opId: OpId;
  readonly reason: unknown;
}

/**
 * What subscribers see, what the host hands the NodesScreen: the screen's own
 * `NodeInspectionView` plus the controller's explicit local `starting` marker. The marker
 * exists because `idle` carries no OpId while a start waits to be answered, and nothing is
 * invented to fill that hole — never a fake id, never a screen type edited to fake a
 * pending run; while `starting` is true the view's phase stays idle with no id.
 */
export interface NodeInspectionSnapshot {
  /** Local only: a start is in flight and its OpId is not answered yet. */
  readonly starting: boolean;
  /** The screen's own inspection snapshot, carried unchanged. */
  readonly inspection: NodeInspectionView;
}

/** One controller's public behavior: the three lifetime controls and the view. */
export interface NodeInspectionController {
  /** The tab's first Nodes open; starts once per lifetime, and a later open does nothing. */
  readonly open: () => void;
  /** The user's explicit Refresh; never a poll, never a hidden retry of a failed open. */
  readonly refresh: () => void;
  /** The lifetime's end (lock, tab close, target end); synchronous reset, then cleanup. */
  readonly dispose: () => void;
  /** The current snapshot, as it stands when read. */
  readonly snapshot: () => NodeInspectionSnapshot;
  /** Follow snapshot changes; the unsubscribe runs at most-anything, exactly as given. */
  readonly subscribe: (listener: () => void) => () => void;
}

/** One run's own state, captured per closure so no callback can touch another lifetime. */
interface Run {
  /** The operation's id once `start` answered; null while it waits. */
  id: OpId | null;
  /** This lifetime is over or this run was retired: its callbacks route nowhere. */
  closed: boolean;
  /** The store showed this run's end (or its start was refused): nothing to cancel. */
  ended: boolean;
  /** The run's own part is over (its end, a follow break, a refused start): events stop. */
  localDone: boolean;
  /** A cancel was asked once; cancellations are requests, so never a second one. */
  cancelRequested: boolean;
  /** The follow's release, once `follow` returned it; null inside the synchronous replay. */
  release: (() => void) | null;
  /** The release ran at most once, whatever the path. */
  released: boolean;
}

export function createNodeInspectionController(options: {
  readonly target: string;
  readonly port: NodeInspectionPort;
  readonly now: () => number;
}): NodeInspectionController {
  const { target, port, now } = options;
  const listeners = new Set<() => void>();
  let current: NodeInspectionSnapshot = emptySnapshot();
  let ownedRun: Run | null = null;
  let opened = false;
  let closed = false;
  let starting = false;
  let phase: NodeInspectionView['phase'] = { kind: 'idle' };
  let lastCompleted: NodeInspectionView['lastCompleted'] = null;

  function emptySnapshot(): NodeInspectionSnapshot {
    return {
      starting: false,
      inspection: { target, phase: { kind: 'idle' }, lastCompleted: null },
    };
  }

  function publish(): void {
    current = { starting, inspection: { target, phase, lastCompleted } };
    for (const listener of [...listeners]) listener();
  }

  function releaseFollowOnce(run: Run): void {
    if (run.released || run.release === null) return;
    run.released = true;
    run.release();
  }

  /** Ask the operation's cancel once; a refusal is the sink's fact alone. */
  function requestCancel(run: Run): void {
    const opId = run.id;
    if (run.cancelRequested || opId === null) return;
    run.cancelRequested = true;
    port.cancel(opId).catch((reason: unknown) => {
      port.onCleanupError({ kind: 'cancel', opId, reason });
    });
  }

  /** Forget an ended operation once; a refused discard is the sink's fact alone. */
  function requestDiscard(run: Run): void {
    const opId = run.id;
    if (opId === null || !run.ended) return;
    port.discard(opId).catch((reason: unknown) => {
      port.onCleanupError({ kind: 'discard', opId, reason });
    });
  }

  /** Retire a run the next one replaces: release once, then discard or cancel as the facts go. */
  function retire(run: Run): void {
    releaseFollowOnce(run);
    if (run.id === null) return;
    if (run.ended) {
      requestDiscard(run);
      return;
    }
    requestCancel(run);
  }

  function onOpView(run: Run, view: OpView): void {
    // This run's lifetime is over, this run was replaced, or the refresh already retired it:
    // an old callback routes nowhere.
    if (run.closed || run !== ownedRun || run.localDone) return;
    // The store's own guard: only this run's answered id's view may speak here.
    if (run.id === null || run.id !== view.opId) return;
    const id = run.id;
    if (view.attachError !== null) {
      // The local following broke: the run is deaf, the operation may still be running, so
      // the phase says the failure with the store's own error while the previous result is
      // kept, the follow is released once, and the operation's cancel is asked once.
      run.localDone = true;
      phase = { kind: 'failed', id, error: view.attachError };
      starting = false;
      releaseFollowOnce(run);
      requestCancel(run);
      publish();
      return;
    }
    const end = view.end;
    if (end === null) {
      // Stage and progress are the screen's own metadata, carried as the store gave them.
      phase = {
        kind: 'running',
        id,
        stage: view.stage,
        progress: view.progress,
      };
      starting = false;
      publish();
      return;
    }
    // The terminal arrived. A second terminal is a stale replay: ignored.
    run.localDone = true;
    run.ended = true;
    if (end.state === 'failed') {
      // The run's own failure: an honest failed phase over the store's error, and the
      // retained previous result stays.
      phase = { kind: 'failed', id, error: end.error };
      publish();
      return;
    }
    let decoded: Outcome<NodeStatus>;
    try {
      decoded = decodeNodeOutcome(end.outcome);
    } catch (reason) {
      // The store's terminal failed the shape validation: an honest failed phase over the
      // decoder's own error, the retained previous result kept, and nothing is fabricated.
      phase = { kind: 'failed', id, error: port.errorOf(reason) };
      publish();
      return;
    }
    if (decoded.status === 'completed') {
      // A genuine new completed result carries its own receipt time, stamped once — a
      // duplicate terminal never arrives twice through the guard above.
      phase = { kind: 'settled', id };
      lastCompleted = { at: now(), outcome: decoded };
    } else {
      // Cancelled outcome: the honest cancelled phase keeps the retained previous result.
      phase = { kind: 'cancelled', id };
    }
    publish();
  }

  async function launch(run: Run): Promise<void> {
    let id: OpId;
    try {
      id = await port.start(target);
    } catch (reason) {
      if (run.closed || run !== ownedRun) return; // Late rejection: no state is restored.
      run.localDone = true;
      phase = { kind: 'failed', id: null, error: port.errorOf(reason) };
      starting = false;
      publish();
      return;
    }
    if (run.closed || run !== ownedRun) {
      // The lifetime ended or the retirement replaced this run while `start` waited:
      // the late id is never followed. Its cancel is asked once, and one discard attempt
      // is made beside it — the store may not have ended it yet (a cancel is a request,
      // not a proof), and any refusal goes to the sink alone, never unhandled.
      run.closed = true;
      const late = run;
      if (!late.cancelRequested) {
        late.cancelRequested = true;
        port.cancel(id).catch((reason: unknown) => {
          port.onCleanupError({ kind: 'cancel', opId: id, reason });
        });
      }
      port.discard(id).catch((reason: unknown) => {
        port.onCleanupError({ kind: 'discard', opId: id, reason });
      });
      return;
    }
    run.id = id;
    phase = { kind: 'running', id, stage: null, progress: null };
    starting = false;
    publish();
    let release: () => void;
    try {
      release = port.follow(id, (view) => onOpView(run, view));
    } catch (reason) {
      // The local following threw before it could be registered: no run follows anything,
      // the phase says the failure, and the operation's cancel is asked once.
      run.localDone = true;
      phase = { kind: 'failed', id, error: port.errorOf(reason) };
      publish();
      requestCancel(run);
      return;
    }
    run.release = release;
    if (run.closed || run !== ownedRun) {
      // The lifetime ended or the run was retired during the synchronous replay window,
      // before the handle came back: release it here, exactly once.
      releaseFollowOnce(run);
    }
  }

  const controller: NodeInspectionController = {
    open: () => {
      if (closed || opened) return;
      opened = true;
      beginRun();
    },
    refresh: () => {
      // Refresh is the explicit retry and the explicit re-check: never before the first
      // open, never a poll, and never a second operation while one is pending or running.
      if (closed || !opened) return;
      if (ownedRun !== null && !ownedRun.localDone) return;
      beginRun();
    },
    dispose: () => {
      if (closed) return;
      closed = true;
      const run = ownedRun;
      ownedRun = null;
      if (run !== null) run.closed = true;
      // Synchronous reset first, whatever the start is waiting on: nothing sensitive stays.
      phase = { kind: 'idle' };
      lastCompleted = null;
      starting = false;
      publish();
      if (run !== null) {
        releaseFollowOnce(run);
        if (run.ended) requestDiscard(run);
        else requestCancel(run);
      }
      listeners.clear();
    },
    snapshot: () => current,
    subscribe: (listener) => {
      // A closed lifetime notifies nothing further; a late subscriber has nothing to see.
      if (closed) return () => {};
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
  };

  function beginRun(): void {
    const previous = ownedRun;
    if (previous !== null) {
      previous.closed = true;
      retire(previous);
    }
    const run: Run = {
      id: null,
      closed: false,
      ended: false,
      localDone: false,
      cancelRequested: false,
      release: null,
      released: false,
    };
    ownedRun = run;
    // While the start waits, the local marker is the only 'starting' fact: the view's
    // phase stays idle and carries no invented id.
    phase = { kind: 'idle' };
    starting = true;
    publish();
    void launch(run);
  }

  return controller;
}
