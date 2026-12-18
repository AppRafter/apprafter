// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The state-only owner of a mock D5 tab's live reads (WI-681): one hook a future tab frame
// mounts once per target, outside the page mounts, that reuses the untouched foundation
// (state/live.ts) and hands each of the three pure screens its read already made.
//
// Precondition this hook does NOT create and must not pretend to: a valid unlocked owner —
// the frame mounts it inside the actual unlocked LockGate and the tab's scope subtree. A new
// scope alone is no grant of anything (the lock swaps the session scope before any unlock);
// the lock's cache wipe stays LockGate's (sessionLocked + dropUnlockedData), and this hook
// wipes nothing, starts no auth, no SSH and no node operation. When the owner's scope has
// ended the hook answers a closed branch with no data at all — no made-up ClusterReach, no
// stale facts dressed as live — and its refresh is inert.
//
// Reads: exactly one `useD5LiveRead` per kind, in stable unconditional hook order, keyed
// ['live', target, kind]. The live switch each kind sees is masked by the section shown —
// status only on Overview, the one shared Top on Overview and Nodes, platform only on
// Platform — so the Top stays one query across Overview↔Nodes with no second observer, no
// extra read, no Platform start from the other pages, and no fresh status poll from Nodes.
// Scope, tab, window and pause gates stay the foundation's; leaving a page only stops that
// kind's polls to come and never aborts a read already waited on.
//
// The wire is injected, never chosen here: exactly the four frozen D5Api read methods, one
// caller-owned ReadId allocator shared by every kind, one cancel-refusal sink. The hosts are
// plain memoized closures over those methods (the receiver kept); constructing them reads
// nothing and starts nothing. No envelope, no report, no LocalRead of our own is invented:
// each kind's view is the query's own state — an error maps through the injected `errorOf`
// even where older data still sits in the cache, and `cachedStatus` is that same status
// query's data (the very ['live', target, 'status'] entry, same object), or null. No
// pressure, health, asOf, semver or last-contact is derived from query metadata.
//
// The explicit `refresh()` refreshes the section shown now — Overview: status + the shared
// Top; Nodes: the Top only; Platform: platform only — and nothing else. `refetch` bypasses
// the query's enabled guard, so the guard is re-checked here against the latest committed
// facts: the owner alive and its scope unended, the tab the shown one, the window visible
// with the saved minimized pause (the live switch being off is fine for a manual refresh —
// `isLivePolling` is asked with it forced on). A handler kept from before the owner's target
// changed is retired: it must not start the new target's reads. `refetch()` never rejects
// (its own promise swallows into the query state), so no rejection is dropped on the floor.

import type { UseQueryResult } from '@tanstack/react-query';
import { useCallback, useEffect, useMemo, useRef, useSyncExternalStore } from 'react';
import type { D5Api } from '../ipc/d5-contracts';
import type { LiveRead } from '../ipc/generated/LiveRead';
import type { PlatformReport } from '../ipc/generated/PlatformReport';
import type { ReadId } from '../ipc/generated/ReadId';
import type { Refresh } from '../ipc/generated/Refresh';
import type { StatusReport } from '../ipc/generated/StatusReport';
import type { TopRead } from '../ipc/generated/TopRead';
import type { UiError } from '../ipc/generated/UiError';
import type { WindowVisibility } from '../ipc/generated/WindowVisibility';
import type { Scope } from '../ipc/lifecycle';
import type { NodesScreenProps } from '../screens/nodes/NodesScreen';
import type { OverviewScreenProps } from '../screens/overview/OverviewScreen';
import type { PlatformScreenProps } from '../screens/platform/PlatformScreen';
import { isLivePolling, type LiveReadHost, useD5LiveRead } from './live';
import { useScope } from './scope';
import { useTabActive } from './tab';

/** The three D.5 screens this owner reads for; the section the tab currently shows. */
export type D5ReadTabSection = 'overview' | 'nodes' | 'platform';

/**
 * The read side of the frozen D5Api this leaf composes — exactly the four methods the wire
 * froze (d5-contracts.ts), with no notifier, inbox or node operation here: `opStartNodeStatus`
 * is deliberately absent, no node inspection belongs to this state owner.
 */
export interface D5ReadTabApi {
  readonly clusterStatus: D5Api['clusterStatus'];
  readonly clusterTop: D5Api['clusterTop'];
  readonly platformShow: D5Api['platformShow'];
  readonly readCancel: D5Api['readCancel'];
}

/** The read views the pure screens already take, typed from their own props — never rebuilt. */
export type D5StatusReadView = OverviewScreenProps['statusRead'];
export type D5TopReadView = OverviewScreenProps['topRead'];
export type D5PlatformReadView = PlatformScreenProps['read'];
export type D5CachedStatus = NodesScreenProps['cachedStatus'];

export interface D5ReadTabOptions {
  /** The one target this owner reads; its keys are ['live', target, kind]. */
  readonly target: string;
  /** The section the tab shows now; masks each kind's live switch (see the header). */
  readonly section: D5ReadTabSection;
  /** The injected wire: the four frozen D5Api methods, no default and no native fallback. */
  readonly api: D5ReadTabApi;
  /**
   * The ONE ReadId allocator for every kind of this owner (and, in the app, of every read):
   * caller-owned and app-unique. No per-kind counter or UUID is made here.
   */
  readonly nextReadId: () => ReadId;
  /** Where a refused `read_cancel`'s reason goes, unmodified and unswallowed. */
  readonly onCancelError: (reason: unknown) => void;
  /** A rejected read's reason, as the UiError the views show. */
  readonly errorOf: (reason: unknown) => UiError;
  /** The saved cadence, passed through to the foundation. */
  readonly refresh: Refresh;
  /** The screen's live switch, a controlled input — the header component is a later leaf. */
  readonly live: boolean;
  /** The window's visibility as the OS reports it (B81); injected, never listened for. */
  readonly visibility: WindowVisibility;
  /** The saved pause-while-hidden switch. */
  readonly pauseHidden: boolean;
}

export interface D5ReadTabResult {
  /** Overview's primary gate, as its props already define it. */
  readonly statusRead: D5StatusReadView;
  /** The one shared Top — Overview's secondary, Nodes' primary. The same query feeds both. */
  readonly topRead: D5TopReadView;
  /** Platform's primary gate, as its props already define it. */
  readonly platformRead: D5PlatformReadView;
  /**
   * The target's cached status read for Nodes' pressure signal: the same status query's data
   * object (or null) — no clone, no second observer, no extra fetch. Its own absences are
   * carried, never classified.
   */
  readonly cachedStatus: D5CachedStatus;
  /** The tab's base polling gate (foundation's `isLivePolling` and the scope alive). */
  readonly polling: boolean;
  /** Refresh the section shown now (see the header); inert when any gate is closed. */
  readonly refresh: () => void;
  /**
   * When the shown section's primary read last SUCCEEDED, as that reached read's own `at`
   * (epoch ms): Overview's status, Nodes' top, Platform's platform — never the secondary Top
   * on Overview, never the notifier's lastContact and never a query-cache clock. A later
   * failure retains it (the age keeps growing with the display clock the frame supplies); a
   * failed or non-reached read never updates it. It is `null` where this section and target
   * have never had a reached read, it belongs to this owner's target and section alone (a new
   * target starts from nothing), and it is `null` once the owner's scope has ended.
   */
  readonly primaryReadAt: number | null;
  /** The shown section's primary read is in flight right now — its poll or a manual refresh. */
  readonly primaryFetching: boolean;
  /** The owner's scope has ended: no data is answered from here, by anyone. */
  readonly closed: boolean;
}

/** What one kind's query state is, in the screens' own words. An error outranks older data. */
type ReadView<T> =
  | { readonly status: 'pending' }
  | { readonly status: 'error'; readonly error: UiError }
  | { readonly status: 'ready'; readonly value: LiveRead<T> };

function viewOf<T>(
  query: UseQueryResult<LiveRead<T>>,
  errorOf: (reason: unknown) => UiError,
): ReadView<T> {
  // An error state is the primary's truth even where a cache entry from an earlier read
  // still sits: the view shows the refusal, not the old facts.
  if (query.isError) return { status: 'error', error: errorOf(query.error) };
  if (query.data !== undefined) return { status: 'ready', value: query.data };
  return { status: 'pending' };
}

/** True from the moment the scope has ended, re-rendering when it does (and if it did). */
function useScopeGone(scope: Scope): boolean {
  const subscribe = useCallback(
    (onStoreChange: () => void) => scope.onGone(onStoreChange),
    [scope],
  );
  return useSyncExternalStore(subscribe, () => scope.gone());
}

export function useD5ReadTab({
  target,
  section,
  api,
  nextReadId,
  onCancelError,
  errorOf,
  refresh,
  live,
  visibility,
  pauseHidden,
}: D5ReadTabOptions): D5ReadTabResult {
  const scope = useScope();
  const active = useTabActive();

  // The three hosts: memoized closures over the injected methods, the receiver kept, the one
  // allocator and the one cancel/error path shared. A host starts nothing by construction.
  const statusHost = useMemo<LiveReadHost<StatusReport>>(
    () => ({
      nextReadId,
      read: (readTarget, id) => api.clusterStatus(readTarget, id),
      readCancel: (id) => api.readCancel(id),
      onCancelError,
    }),
    [api, nextReadId, onCancelError],
  );
  const topHost = useMemo<LiveReadHost<TopRead>>(
    () => ({
      nextReadId,
      read: (readTarget, id) => api.clusterTop(readTarget, id),
      readCancel: (id) => api.readCancel(id),
      onCancelError,
    }),
    [api, nextReadId, onCancelError],
  );
  const platformHost = useMemo<LiveReadHost<PlatformReport>>(
    () => ({
      nextReadId,
      read: (readTarget, id) => api.platformShow(readTarget, id),
      readCancel: (id) => api.readCancel(id),
      onCancelError,
    }),
    [api, nextReadId, onCancelError],
  );

  // One foundation hook per kind, stable and unconditional; the section alone masks whose
  // live switch is on. Everything else — scope, tab, window, pause, cancellation — is the
  // foundation's own, untouched.
  const statusQuery = useD5LiveRead<StatusReport>({
    target,
    kind: 'status',
    host: statusHost,
    refresh,
    live: live && section === 'overview',
    visibility,
    pauseHidden,
  });
  const topQuery = useD5LiveRead<TopRead>({
    target,
    kind: 'top',
    host: topHost,
    refresh,
    live: live && (section === 'overview' || section === 'nodes'),
    visibility,
    pauseHidden,
  });
  const platformQuery = useD5LiveRead<PlatformReport>({
    target,
    kind: 'platform',
    host: platformHost,
    refresh,
    live: live && section === 'platform',
    visibility,
    pauseHidden,
  });

  const closed = useScopeGone(scope);

  // The header's freshness fact (WI-963): the shown section's PRIMARY read — Overview's
  // status, Nodes' top, Platform's platform — never the secondary Top on Overview. A reached
  // read wires its own `at` (no extra call, no notifier contact, no cache clock); a later
  // failure or a non-reached answer retains the last success of THAT section; nothing
  // crosses a target, a section or an owner, and a closed owner answers null.
  const primaryQuery =
    section === 'overview' ? statusQuery : section === 'nodes' ? topQuery : platformQuery;
  // A reached answer wires its own `at`; an error, a non-reached answer and a pending read
  // wire nothing (the retention below carries the last success, if there was one).
  const primaryData = primaryQuery.data;
  const reachedNow =
    primaryQuery.isError || primaryData === undefined || primaryData.reach.status !== 'reached'
      ? null
      : primaryData.at;
  // The last success is tracked PER PRIMARY SECTION under THIS owner — one record per owner
  // (its own scope and immutable target), one instant per section's primary — so a section's
  // retained age survives work done on the other sections, and a replacement owner for the
  // same target name (a new scope, a fresh record) never inherits the previous owner's.
  const lastReachedRef = useRef<{
    scope: Scope;
    target: string;
    at: { overview: number | null; nodes: number | null; platform: number | null };
  } | null>(null);
  useEffect(() => {
    if (reachedNow === null) return;
    const previous = lastReachedRef.current;
    const record =
      previous !== null && previous.scope === scope && previous.target === target
        ? previous
        : { scope, target, at: { overview: null, nodes: null, platform: null } };
    record.at[section] = reachedNow;
    lastReachedRef.current = record;
  }, [reachedNow, scope, target, section]);
  const retained = lastReachedRef.current;
  const retainedAt =
    retained !== null && retained.scope === scope && retained.target === target
      ? retained.at[section]
      : null;
  const primaryReadAt = reachedNow ?? retainedAt ?? null;

  // The manual refresh reads the latest committed facts, never its render's snapshot: the
  // owner stops at its unmount and at its scope's end, whoever still holds the handler.
  const aliveRef = useRef(true);
  useEffect(() => {
    aliveRef.current = true;
    return () => {
      aliveRef.current = false;
    };
  }, []);
  useEffect(() => scope.onGone(() => (aliveRef.current = false)), [scope]);

  const factsRef = useRef<{
    target: string;
    section: D5ReadTabSection;
    active: boolean;
    visibility: WindowVisibility;
    pauseHidden: boolean;
    closed: boolean;
    refetchStatus: () => Promise<unknown>;
    refetchTop: () => Promise<unknown>;
    refetchPlatform: () => Promise<unknown>;
  } | null>(null);
  useEffect(() => {
    factsRef.current = {
      target,
      section,
      active,
      visibility,
      pauseHidden,
      // Read the scope directly too: the store's own notify cannot be missed from here on.
      closed: closed || scope.gone(),
      refetchStatus: () => statusQuery.refetch(),
      refetchTop: () => topQuery.refetch(),
      refetchPlatform: () => platformQuery.refetch(),
    };
  });

  const refreshNow = useCallback(() => {
    const facts = factsRef.current;
    if (facts === null) return;
    // A handler kept from before the owner's target changed is retired: the tab's mount may
    // survive a rename, but its old reads must not start the new target's work.
    if (facts.target !== target) return;
    if (!aliveRef.current || facts.closed) return;
    // `refetch` bypasses the query's enabled, so the gate is checked here, latest, with the
    // live switch forced on: a manual refresh works with the switch off, and still honours
    // the tab, the window and the saved minimized pause.
    if (
      !isLivePolling({
        tabActive: facts.active,
        live: true,
        visibility: facts.visibility,
        pauseHidden: facts.pauseHidden,
      })
    ) {
      return;
    }
    const current =
      facts.section === 'overview'
        ? [facts.refetchStatus, facts.refetchTop]
        : facts.section === 'nodes'
          ? [facts.refetchTop]
          : [facts.refetchPlatform];
    for (const refetch of current) void refetch().catch(() => undefined);
  }, [target]);

  // The closed owner answers nothing: no data, no cached status, no work.
  if (closed) {
    return {
      statusRead: { status: 'pending' },
      topRead: { status: 'pending' },
      platformRead: { status: 'pending' },
      cachedStatus: null,
      polling: false,
      refresh: refreshNow,
      primaryReadAt: null,
      primaryFetching: false,
      closed: true,
    };
  }
  return {
    statusRead: viewOf(statusQuery, errorOf),
    topRead: viewOf(topQuery, errorOf),
    platformRead: viewOf(platformQuery, errorOf),
    // The very ['live', target, 'status'] entry's data — the same object the status view
    // carries when it is ready. Nothing is derived from it here.
    cachedStatus: statusQuery.data ?? null,
    polling: isLivePolling({ tabActive: active, live, visibility, pauseHidden }),
    refresh: refreshNow,
    primaryReadAt,
    primaryFetching: primaryQuery.isFetching,
    closed: false,
  };
}
