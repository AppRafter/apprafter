// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The tray's one shared truth (WI-898/952): the ['tray'] query holds `tray_info`'s cached
// answer — the four-state capability and the pending first-close request, if any — and both
// consumers read that one entry. The owner is the app-lifetime TrayHost (shell/TrayHost.tsx,
// mounted inside QuitGate and outside LockGate): it installs the single `tray-changed` listener
// before the first read — the query waits for that registration, as the lock read waits for
// its own (state/lock.ts) — and every hint lands as one coalesced cancel-and-refetch, so a
// burst of hints is one read and a read in flight never answers stale. Everything else here is
// passive: Settings and the notice read the cache through useSyncExternalStore and can never
// fetch, listen, poll or become the entry's owner (state/notifier.ts's pattern).
//
// The tray works while locked (`tray_info` and `tray_notice_reply` are answered while locked,
// ipc/generated/commands.ts), and the host that owns the query survives a lock — so the entry
// is kept while locked (state/lock.ts KEPT_WHILE_LOCKED): it carries no secret, only a
// capability status and a native request id. The lock itself and the settings copy are NOT
// read here by a second listener or a fetch of their own: their entries are the gate's and the
// ThemeController's, and the notice only reads what they wrote.
//
// Retired work never speaks: a reply continuation is anchored to the owner registration that
// asked for it and to the presented request's identity token, so a StrictMode replay (whose
// cleanup drops only its own listener attempt) and a real teardown (which retires the owner)
// both leave late reads, replies and errors without effect; a superseded request id retires
// every reply minted for the one it replaced. Nothing here parses, mints or judges a request
// id: the native shell remains the sole token and eligibility authority, and an answer is
// presentation only — a Continue acknowledgement never claims the window hid.
import { hashKey, type QueryClient, useQueryClient } from '@tanstack/react-query';
import { useCallback, useSyncExternalStore } from 'react';
import { trayInfo, uiErrorOf } from '../ipc/api';
import type { LockState } from '../ipc/generated/LockState';
import type { Settings } from '../ipc/generated/Settings';
import type { TrayCapability as GeneratedTrayCapability } from '../ipc/generated/TrayCapability';
import type { TrayInfo } from '../ipc/generated/TrayInfo';
import type { TrayCapability } from '../shell/settings/TraySettings';
import { LOCK_KEY } from './lock';
import { SETTINGS_KEY } from './settings';

export const TRAY_KEY = ['tray'] as const;

/** Resolved by the first registration of the tray listener that stays; per query client. */
interface FirstListener {
  readonly promise: Promise<void>;
  readonly resolve: () => void;
  registered: boolean;
}

const firstListeners = new WeakMap<QueryClient, FirstListener>();

function firstTrayListenerOf(client: QueryClient): FirstListener {
  let first = firstListeners.get(client);
  if (first === undefined) {
    let resolve!: () => void;
    const promise = new Promise<void>((res) => (resolve = res));
    first = { promise, resolve, registered: false };
    firstListeners.set(client, first);
  }
  return first;
}

/**
 * A registration landed: the first one that stays releases the query's own read (the listener
 * is in place, so what the read answers is what is current), and any later one — a remount's —
 * reads again, since what changed while nothing listened is heard of no other way.
 */
export function trayListenerLanded(client: QueryClient): void {
  const first = firstTrayListenerOf(client);
  if (!first.registered) {
    first.registered = true;
    first.resolve();
  } else {
    void client.refetchQueries({ queryKey: TRAY_KEY, exact: true });
  }
}

/** The owner's read: no earlier than the listener's registration, then the cached answer. */
export async function readTrayInfoAfterListener(client: QueryClient): Promise<TrayInfo> {
  await firstTrayListenerOf(client).promise;
  return trayInfo();
}

/**
 * What the page shows of a tray read. No answer yet is honestly pending — the capability is
 * "not checked", never guessed — and a failed read says why in the read's own safe words.
 */
export interface TrayRead {
  readonly data: TrayInfo | undefined;
  readonly error: Error | null;
  readonly isPending: boolean;
  readonly isError: boolean;
}

/**
 * The tray answer, read from the owner's cache entry only: a passive subscription that never
 * starts a fetch (state/notifier.ts's pattern), so Settings can never become a second owner.
 */
export function useTrayInfo(): TrayRead {
  const state = useQueryEntryState(TRAY_KEY);
  return {
    data: state?.data as TrayInfo | undefined,
    error: state?.error ?? null,
    isPending: state === null || state.status === 'pending',
    isError: state?.status === 'error',
  };
}

/** The lock and the settings as the cache holds them, for the notice's copy only. */
export interface NoticeFacts {
  /** The gate's lock entry: `undefined` only before the gate's own read first answered. */
  readonly locked: boolean | undefined;
  /** The theme controller's settings entry: `undefined` only before its read first answered. */
  readonly settings: Settings | undefined;
  /**
   * WI-953: whether BOTH canonical copy-fact entries are settled successes right now —
   * the readiness handshake's truth about the lock and the settings. Absent entries and
   * settled errors bar the facts even when old data is retained; a plain lock/unlock keeps
   * them usable (the lock entry is kept while locked and updated, never removed). The one
   * cache, the entries' own owners: no extra query, listener or IPC of any kind.
   */
  readonly factsUsable: boolean;
}

/**
 * The notice's copy facts, read passively from the entries their own owners wrote: the
 * LockGate stays the sole authority for the lock lifecycle and the one `lock-changed` listener
 * stays the gate's, so the notice reads — never re-listens, never re-fetches.
 */
export function useNoticeFacts(): NoticeFacts {
  const lock = useQueryEntryState(LOCK_KEY);
  const settings = useQueryEntryState(SETTINGS_KEY);
  return {
    locked: (lock?.data as LockState | undefined)?.locked,
    settings: settings?.data as Settings | undefined,
    factsUsable: lock?.status === 'success' && settings?.status === 'success',
  };
}

/** The cache entry's own state object for `key`, stable between changes; null when absent. */
function useQueryEntryState(key: readonly unknown[]): QueryEntryState | null {
  const client = useQueryClient();
  const cache = client.getQueryCache();
  const subscribe = useCallback(
    (onChange: () => void) => {
      const hash = hashKey(key);
      // Off the render phase: an owner can add its query mid-render; the leaf reads after it.
      const queued = new Set<ReturnType<typeof setTimeout>>();
      const unsubscribe = cache.subscribe((event) => {
        if (event.query.queryHash !== hash) return;
        const timer = setTimeout(() => {
          queued.delete(timer);
          onChange();
        }, 0);
        queued.add(timer);
      });
      return () => {
        unsubscribe();
        for (const timer of queued) clearTimeout(timer);
        queued.clear();
      };
    },
    [cache, key],
  );
  return useSyncExternalStore(
    subscribe,
    () => cache.find({ queryKey: key })?.state ?? null,
    () => null,
  );
}

interface QueryEntryState {
  status: string;
  data?: unknown;
  error?: Error | null;
}

/**
 * The Settings rows' capability, from the one shared read: the generated answer as it is; no
 * answer yet is `unknown` ("not been checked"), a failed read is `unknown` with the refusal's
 * own safe words as the reason — saved preferences are never forced false by either.
 */
export function trayCapabilityOf(read: TrayRead): TrayCapability {
  if (read.data !== undefined) return viewCapability(read.data.capability);
  if (read.isPending) return { status: 'unknown' };
  const reason = read.error === null ? undefined : uiErrorOf(read.error).message;
  return reason === undefined ? { status: 'unknown' } : { status: 'unknown', reason };
}

/** The wire's capability, state for state; a missing reason (`null`) is the view's absent one. */
function viewCapability(capability: GeneratedTrayCapability): TrayCapability {
  switch (capability.status) {
    case 'available':
      return { status: 'available' };
    case 'unknown':
      return capability.reason === null
        ? { status: 'unknown' }
        : { status: 'unknown', reason: capability.reason };
    case 'unavailable':
      return { status: 'unavailable', reason: capability.reason };
    case 'unsupported':
      return { status: 'unsupported', reason: capability.reason };
  }
}
