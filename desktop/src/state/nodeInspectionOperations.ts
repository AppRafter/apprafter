// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The concrete operations-store adapter behind the pure node inspection controller (WI-677):
// it binds `NodeInspectionPort`'s follow/cancel/discard to the desktop's canonical operations
// store (`ipc/operations.ts`) — the same attach/watchOperations/operationsSnapshot/op_cancel/
// op_discard machinery every screen already uses — so the controller runs a real `node status`
// operation through no new IPC shape, no registry, no query, no cache and no native activation.
//
// Dormancy: the factory only wires closures. It never starts an operation (`start` is required
// and injected — the future native host or a test owns `opStartNodeStatus`), never follows one,
// never touches store state, never polls, and is never imported by application startup.
//
// follow(opId, onView): exactly one global store listener and one attach follower per follow.
// Every store publish re-reads this id's view out of the operations snapshot and hands the
// object the store published to `onView` as its exact self — never a copy, a rebuild or new
// business data. A view whose reference did not change since the last delivery (an unrelated
// operation published) is not re-delivered; a view speaking under a malformed map key whose own
// `opId` does not match the followed id is rejected; everything after the release is ignored.
//
// Release: idempotent, and it silences this follow's own callback BEFORE the attach is dropped
// — the store's detach publishes synchronously (`forgetLive`), and a listener still registered
// through that publish must not resurrect a view the follow no longer owns; then the owned
// attach's releaser runs exactly once and the global listener is removed. The canonical store
// coalesces followers, so two follows of one id share one subscription and one release never
// detaches the other.
//
// cancel/discard: the store's own promises and rejections pass through unchanged — the
// controller routes refusals to its mandatory sink; the adapter never retries, never polls,
// never swallows and never converts. `errorOf` and `onCleanupError` are the controller's own
// tools, passed through exactly as given. No cancellation acknowledgement is ever treated as an
// end here: the adapter holds no run state at all — the controller's facts stay the controller's.
//
// Reported unsatisfied guarantee, not hidden: if `attach`'s own synchronous publish throws
// because ANOTHER module's already-registered listener throws, `attach` never hands its
// releaser over and no public API can undo its follower increment. The adapter then removes its
// own listener and rethrows, but that one follower count is left behind by the store itself.
// Throwing listeners beyond the public store contracts are certified nowhere here.

import type { D5Api } from '../ipc/d5-contracts';
import type { OpId } from '../ipc/generated/OpId';
import type { UiError } from '../ipc/generated/UiError';
import {
  attach,
  cancel,
  discard,
  type OpView,
  operationsSnapshot,
  watchOperations,
} from '../ipc/operations';
import type { NodeInspectionCleanupFailure, NodeInspectionPort } from './nodeInspection';

/**
 * The operations store's existing public surface, with the same signatures the module exports,
 * so a publish-order or setup-failure test can inject a store of the same shape; the default is
 * the real module itself, and an injected store is for races and errors alone — never to fake
 * Core facts.
 */
export interface NodeInspectionOperationsStore {
  readonly watchOperations: (listener: () => void) => () => void;
  readonly operationsSnapshot: () => ReadonlyMap<OpId, OpView>;
  readonly attach: (opId: OpId) => () => void;
  readonly cancel: (opId: OpId) => Promise<void>;
  readonly discard: (opId: OpId) => Promise<void>;
}

/** The canonical operations module, bound as it is. */
const canonicalStore: NodeInspectionOperationsStore = {
  watchOperations,
  operationsSnapshot,
  attach,
  cancel,
  discard,
};

/**
 * The follow over one store. Registration and attach order, chosen explicitly: the global
 * listener registers FIRST, so `attach`'s own synchronous publish is already an ordinary
 * delivery of the store's then-current view (the controller's synchronous-replay ownership
 * contract is honored through the store's own publish, not through a second path), and the
 * delivery after `attach` returns guarantees the freshest snapshot view even if a publish fell
 * into the attach call itself. Nothing is lost: every publish after registration is delivered,
 * and the post-attach delivery re-reads the current snapshot; nothing is duplicated: the
 * reference guard makes an unchanged view re-read a no-op.
 */
const followOverStore =
  (store: NodeInspectionOperationsStore) =>
  (opId: OpId, onView: (view: OpView) => void): (() => void) => {
    /** False once the release ran: then the follow is deaf, whatever the store still holds. */
    let closed = false;
    /** The last view handed out; a re-read of the same object is not a new fact. */
    let lastDelivered: OpView | undefined;

    const deliver = (): void => {
      if (closed) return;
      const view = store.operationsSnapshot().get(opId);
      if (
        // Nothing under this id (yet), an unchanged view (an unrelated operation published), a
        // malformed map key speaking for another id, or a second delivery of the same object:
        // none of these is this follow's to forward.
        view === undefined ||
        view === lastDelivered ||
        view.opId !== opId
      ) {
        return;
      }
      lastDelivered = view;
      onView(view);
    };

    const unlisten = store.watchOperations(deliver);
    let detach: () => void;
    try {
      detach = store.attach(opId);
    } catch (reason) {
      // Attach refused before it could hand its releaser over: the one thing this follow
      // acquired is the listener, and it goes before the throw leaves the follow. (If the
      // store's attach had already acquired a follower when its publish threw, that follower
      // is the store's own loss — the reported unsatisfied guarantee above.)
      unlisten();
      throw reason;
    }
    try {
      deliver();
    } catch (reason) {
      // The registration's first delivery threw (the third-party `onView`): the acquired
      // watcher and the owned attach both go, exactly once, silenced first, and the throw is
      // the controller's honest follow failure.
      closed = true;
      detach();
      unlisten();
      throw reason;
    }
    return () => {
      if (closed) return;
      // Stop this follow's own callback before detaching: the store's detach publishes
      // synchronously, and a view published there belongs to nobody this follow owns.
      closed = true;
      detach();
      unlisten();
    };
  };

/** Everything `NodeInspectionPort` needs, as its integration host will supply it. */
export interface NodeInspectionPortOptions {
  /**
   * The operation start the caller owns — exactly `D5Api['opStartNodeStatus']`
   * (`(target: string) => Promise<OpId>`). There is no default: nothing native is activated by
   * this adapter.
   */
  readonly start: D5Api['opStartNodeStatus'];
  /** The standard rejection conversion, passed through as the controller requires it. */
  readonly errorOf: (reason: unknown) => UiError;
  /** The mandatory cleanup-failure sink, passed through as the controller requires it. */
  readonly onCleanupError: (failure: NodeInspectionCleanupFailure) => void;
  /**
   * The store to bind; absent, the canonical operations module. A test may inject one of the
   * same public signatures to control publish timing and setup failures alone.
   */
  readonly store?: NodeInspectionOperationsStore;
}

/**
 * The concrete `NodeInspectionPort`: `start` passes through, `follow`/`cancel`/`discard` bind
 * the canonical operation store, and the rejection conversion and the cleanup sink are the
 * controller's own tools, unchanged. Constructing it starts nothing and follows nothing.
 */
export function createNodeInspectionPort(options: NodeInspectionPortOptions): NodeInspectionPort {
  const { start, errorOf, onCleanupError } = options;
  const store = options.store ?? canonicalStore;
  return {
    start: (target) => start(target),
    follow: followOverStore(store),
    // The store's own calls, unguarded and unconverted: a refusal is the controller's sink
    // fact, never an unhandled rejection here, never a retry or a poll, and never its success.
    cancel: (opId) => store.cancel(opId),
    discard: (opId) => store.discard(opId),
    errorOf,
    onCleanupError,
  };
}
