// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The tab-owned host that binds the B82 node inspection controller (WI-677, through the
// canonical operations adapter WI-679) to one real `Scope` lifetime: exactly one controller per
// host, whose end is the scope's end — the lock's session scope, a tab view's scope, or a
// target's own scope end (ipc/lifecycle.ts). The host owns no React, no lock listener, no
// global map and no extra IPC: the tab's existing scope ends are its only lifecycle facts
// (a tab closes, the session locks, the parent ends) and explicit disposal.
//
// Dormancy: constructing a host starts nothing, subscribes nowhere and follows nothing — the
// first explicit `open()` is the only start, the explicit `refresh()` is the only re-check, and
// nothing polls. A hidden page keeps its host and its last result: hiding is NO call at all,
// and there is no method for it. Everything the port and the clock are is injected by the
// caller; there is no default start and no native activation here.
//
// Safety: the scope's `onGone` is the host's only registration, bound to the same synchronous
// drop the controller's own `dispose` performs — when the scope ends, the snapshot resets to
// the empty idle view before `end()` returns and only then the owned unsubscribe/cancel/discard
// run. A scope gone before the construction fires `onGone` during the registration itself, so
// the host is born already disposed: `open`, `refresh` and `subscribe` route into a closed
// lifetime and are forever inert (no start, no events). An explicit `dispose` unregisters the
// scope listener exactly once and disposes the controller exactly once, robust to the
// callback-before-handle window: the unregister runs before the controller's cleanup, so a
// downstream cooperative cleanup failure cannot leave the host's own scope binding behind.
//
// Deliberately absent: the raw controller object (a caller could dispose or open past the
// scope listener), a lock IPC listener (an async-release channel the host must not own), and
// any auto-open on unlock or visibility. Unlock is NOT a reactivation: the caller that owns the
// tab creates a fresh scope and a fresh host in the new unlocked lifetime and decides itself
// when to open it. Target changes are never this host's business: one immutable target per
// scope-host; a new target means a new scope and a new host.
import type { Scope } from '../ipc/lifecycle';
import {
  createNodeInspectionController,
  type NodeInspectionPort,
  type NodeInspectionSnapshot,
} from './nodeInspection';

/**
 * The host's public behavior: the controller's four lifetime controls and its view, same
 * signatures and guarantees — open starts only on the first call per lifetime, refresh is the
 * user's explicit check, dispose ends the lifetime synchronously, the snapshot is the
 * controller's own stable object between real updates, subscribe follows snapshot changes.
 */
export interface NodeInspectionHost {
  /** The tab's first Nodes open; a later open never starts again. */
  readonly open: () => void;
  /** The user's explicit Refresh; never before the first open, never a poll. */
  readonly refresh: () => void;
  /** The lifetime's end, synchronous — the scope's end or an explicit caller call. */
  readonly dispose: () => void;
  /** The current snapshot, as it stands when read. */
  readonly snapshot: () => NodeInspectionSnapshot;
  /** Follow snapshot changes; after the host ended, a subscription has nothing to see. */
  readonly subscribe: (listener: () => void) => () => void;
}

/**
 * One host for one scope's inspection lifetime of one target over one injected port and clock.
 * The controller is built eagerly and stays inert until `open`; the scope's end — however and
 * whenever it comes — is the host's `dispose`.
 */
export function createNodeInspectionHost(options: {
  /** The real scope the tab (or overlay, or session) lives in; its end is the host's end. */
  readonly scope: Scope;
  /** The one target this host inspects; immutable for the host's lifetime. */
  readonly target: string;
  /** The injected operation port (WI-679 adapter over the canonical store, or a test fake). */
  readonly port: NodeInspectionPort;
  /** The injected clock, for the completed result's receipt time. */
  readonly now: () => number;
}): NodeInspectionHost {
  const { scope, target, port, now } = options;
  // Exactly one controller instance per host; its constructor starts nothing.
  const controller = createNodeInspectionController({ target, port, now });
  let disposed = false;
  // The unregister, real only once the scope returned its handle; `onGone` on a scope that
  // already ended runs the end at once (before this assignment), and the host is then simply
  // already disposed — disposal stays exactly-once through this window.
  let offScope: () => void = () => {};
  const dispose = (): void => {
    if (disposed) return;
    disposed = true;
    // Unregister our own scope binding first, and never leave it behind on a downstream
    // cleanup's cooperative failure; then the controller's synchronous drop runs.
    try {
      offScope();
    } finally {
      offScope = () => {};
      controller.dispose();
    }
  };
  offScope = scope.onGone(dispose);
  return {
    open: () => controller.open(),
    refresh: () => controller.refresh(),
    dispose,
    // The controller's own stable object between real updates; no wrapping per read.
    snapshot: () => controller.snapshot(),
    // The controller's own guards: a closed lifetime notifies nothing and answers a noop.
    subscribe: (listener) => controller.subscribe(listener),
  };
}
