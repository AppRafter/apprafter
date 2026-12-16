// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The D.5 live-read foundation (§4.12, D.5-g; overview §3.5, B80/B81): the host interface over
// the future per-read IPC methods, the local abort wrapper that turns a query's signal into one
// read_cancel, the polling policy, and the one hook a tab mounts per (target, kind). Nothing
// here invokes or listens: the host is injected by the future tab-level owner (an adapter over
// the frozen D5Api read shapes — target and ReadId on the wire, never the signal), the cadence
// and the window's visibility are injected settings, and the data is the read's LiveRead,
// carried exactly as the read answered it.
//
// ONE owner per (target, kind, identity): the key is ['live', target, kind] — plus the
// identity's own parts where the kind names one (the app-status drill-in's registration and
// workload pick) — and the future screen
// integration mounts one hook instance per tab — never a second observer beside the Overview's
// or Nodes' own Top. While the session is unlocked the last data stays cached per target/kind —
// a tab's cache may outlive its close until the lock (overview §3.5) — and the existing lock
// boundary (LockGate's sessionLocked + dropUnlockedData) removes every 'live' key, hidden
// tabs' included. Nothing here wipes a hidden tab's cache, and no hidden-lifetime registration
// is promised: an effect's callback is gone while its tab is hidden.
import { type UseQueryResult, useQuery, useQueryClient } from '@tanstack/react-query';
import { useEffect, useMemo } from 'react';
import type { LiveRead } from '../ipc/generated/LiveRead';
import type { ReadId } from '../ipc/generated/ReadId';
import type { Refresh } from '../ipc/generated/Refresh';
import type { WindowVisibility } from '../ipc/generated/WindowVisibility';
import { useScope } from './scope';
import { useTabActive } from './tab';

/**
 * The read side of the future D5Api, one kind's shape of it: an id the read is known by, the
 * read itself for a target, its cancel, and where a refused cancel's reason goes. A refusal is
 * handed over as the unknown it is — never classified, never swallowed — because the cancel's
 * answer is the wire's business, not this wrapper's.
 */
export interface LiveReadHost<T> {
  readonly nextReadId: () => ReadId;
  readonly read: (target: string, id: ReadId) => Promise<LiveRead<T>>;
  readonly readCancel: (id: ReadId) => Promise<void>;
  readonly onCancelError: (reason: unknown) => void;
}

/** The five live reads a screen can own; one hook instance per (target, kind [, identity]), at
 *  tab level. `apps` is D.6's registration list (WI-1053/1054); `app-status` is D.6's one
 *  registration's drill-in (WI-1057/1058) — its identity below names the registration and the
 *  workload pick. All of them ride the same read-cancel discipline. */
export type LiveKind =
  | 'status'
  | 'top'
  | 'platform'
  | 'apps'
  | 'app-status'
  | 'approvals'
  | 'plan'
  | 'data-db'
  | 'data-db-status'
  | 'data-volume'
  | 'data-volume-status'
  | 'data-secret'
  | 'data-repo-creds'
  | 'data-repo-creds-detail'
  | 'network-domains'
  | 'network-egress'
  | 'backup-status';

/**
 * One read under a query's signal: the signal is this wrapper's local state alone — never an
 * argument on the host's methods. Aborted before it began, it starts nothing: no id, no read,
 * and the signal's own reason tells the query so. The listener is in place before the read is
 * asked, so a read that aborts synchronously inside itself is heard too. An abort while the
 * read runs cancels its id once; a refused cancel goes to `onCancelError` as the unknown reason
 * it is, never swallowed and never turned into an error of our own. Once the read settles, the
 * wrapper is detached — a later abort is no one's cancel — and the read's answer, or its error,
 * passes through unmodified.
 */
export async function readWithAbort<T>(
  host: LiveReadHost<T>,
  target: string,
  signal: AbortSignal,
): Promise<LiveRead<T>> {
  if (signal.aborted) throw signal.reason;
  const id = host.nextReadId();
  let cancelled = false;
  const onAbort = (): void => {
    if (cancelled) return;
    cancelled = true;
    host.readCancel(id).catch((reason: unknown) => host.onCancelError(reason));
  };
  signal.addEventListener('abort', onAbort, { once: true });
  try {
    return await host.read(target, id);
  } finally {
    signal.removeEventListener('abort', onAbort);
  }
}

/** The saved cadence, as its exact milliseconds. */
const REFRESH_MS: Record<Refresh, number> = {
  '5': 5_000,
  '15': 15_000,
  '30': 30_000,
  '60': 60_000,
};

export function refreshMs(refresh: Refresh): number {
  return REFRESH_MS[refresh];
}

/** What a live read polls on: the tab, the live switch, the window, and the saved pause. */
export interface LivePollingGate {
  /** The surrounding tab is the one shown. */
  readonly tabActive: boolean;
  /** The screen's live switch is on. */
  readonly live: boolean;
  /** The window's visibility as the OS reports it (B81); `minimized` null where it does not. */
  readonly visibility: WindowVisibility;
  /** The saved pause-while-hidden switch. */
  readonly pauseHidden: boolean;
}

/**
 * Whether a live read polls now: its tab shown, its live switch on, and its window visible —
 * a hidden window pauses whatever the switches say (the tray lives there), and the minimized
 * pause applies only where the OS can say. `minimized === null` is an unknown, never a claim.
 */
export function isLivePolling({
  tabActive,
  live,
  visibility,
  pauseHidden,
}: LivePollingGate): boolean {
  if (!tabActive || !live || !visibility.visible) return false;
  return !(visibility.minimized === true && pauseHidden);
}

export interface D5LiveReadOptions<T> {
  /** The target this owner reads; its key is ['live', target, kind]. */
  readonly target: string;
  readonly kind: LiveKind;
  /**
   * The read's identity within its kind, as extra key parts after the kind — D.6's
   * app-status read names its registration and its workload pick (null included) as two
   * SEPARATE parts, so one registration's answer can never be shown for another's and the
   * cancellation below stays exact. Absent for the per-kind singletons (status, top,
   * platform, apps). The array must be referentially stable while its contents stand (the
   * caller memoizes it): the key and the cancellation effect hang off its identity.
   */
  readonly identity?: readonly (string | null)[];
  /** The injected host: the future D5Api's read shapes, no signal on the wire. */
  readonly host: LiveReadHost<T>;
  readonly refresh: Refresh;
  readonly live: boolean;
  readonly visibility: WindowVisibility;
  readonly pauseHidden: boolean;
}

/**
 * One live read's query — ONE owner per (target, kind, identity); the future tab-level
 * integration mounts one instance per tab (per exact registration + workload pick for the
 * app-status drill-in). It polls only while its tab is shown, its live switch is on, its
 * scope lives and its window is visible per the saved pause, at the saved cadence; no retry,
 * no refetch on focus (live data refreshes on its own interval). The tab hiding (its
 * TabContext or its real <Activity>), an unmount, its identity changing and its scope's end
 * cancel exactly this key — the in-flight read's readCancel runs once through the signal —
 * and the last data stays cached while the session is unlocked; a cancelled read's late
 * answer cannot replace it. A window pause or a live toggle only stops the polls to come: a
 * read already waited on runs on. The scope's `gone` is re-read by the enabled guard at
 * every start, so an interval that outlives its scope starts no work — but a hidden tab's
 * effect is gone with its cleanup: the lock, not the effect, is what drops a hidden tab's
 * cache.
 */
export function useD5LiveRead<T>({
  target,
  kind,
  identity,
  host,
  refresh,
  live,
  visibility,
  pauseHidden,
}: D5LiveReadOptions<T>): UseQueryResult<LiveRead<T>> {
  const active = useTabActive();
  const scope = useScope();
  const client = useQueryClient();
  const queryKey = useMemo(
    () => ['live', target, kind, ...(identity ?? [])] as const,
    [target, kind, identity],
  );

  // While the tab is shown: its scope ending (the tab closed, the lock) cancels the owned read
  // at once. Unregistering on hide — the same cleanup is the hide's and the unmount's cancel of
  // exactly this key, for a read the hide catches still in flight; a hidden tab has none left.
  useEffect(() => {
    if (!active) return;
    const cancel = () => {
      void client.cancelQueries({ queryKey, exact: true });
    };
    const offGone = scope.onGone(cancel);
    return () => {
      offGone();
      cancel();
    };
  }, [active, client, queryKey, scope]);

  return useQuery({
    queryKey,
    queryFn: ({ signal }) => readWithAbort(host, target, signal),
    // A function, so every start re-reads the scope and the gates: a scope that ended
    // mid-interval starts no work, and a pause (the window hidden, the live switch off) only
    // keeps the interval from being scheduled — the waiter of a read already running is not
    // cancelled here.
    enabled: () =>
      !scope.gone() && isLivePolling({ tabActive: active, live, visibility, pauseHidden }),
    refetchInterval: refreshMs(refresh),
    retry: false,
    refetchOnWindowFocus: false,
    // A background tab never polls (spec §4.1), whatever React does with its hidden subtree.
    subscribed: active,
  });
}
