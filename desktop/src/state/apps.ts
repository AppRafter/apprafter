// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Applications tab's own live reads (WI-1054, WI-1058): each is one `useD5LiveRead` —
// the list one per (target, 'apps'), the drill-in one per (target, 'app-status',
// registration, workload pick) — mounted by the Apps section's host alone — never a second
// observer beside the D.5 reads and never a second id allocator. The wire is injected: the
// frozen `D6Api['appList']`/`D6Api['appStatus']` shapes plus the window's ONE app-unique
// ReadId allocator (`ReadTabPreviewOwner.nextReadId`) and the existing `read_cancel` path,
// exactly the composition `useD5ReadTab` makes for its three kinds. Everything else —
// scope, tab, window and pause gates, the local abort wrapper, the cancellation on hide and
// on the scope's end, the late-result protection — is the untouched foundation
// (state/live.ts). The drill-in's identity carries the registration and the workload pick
// (null included) as separate key parts, so one registration's answer can never be another's
// and a cancel stays exact. A failed read is an answer (its reach with no report), a
// rejection is the query's error; neither is classified here.

import type { UseQueryResult } from '@tanstack/react-query';
import { useMemo } from 'react';
import type { AppListRow } from '../ipc/generated/AppListRow';
import type { LiveRead } from '../ipc/generated/LiveRead';
import type { NamedRegistration } from '../ipc/generated/NamedRegistration';
import type { ReadId } from '../ipc/generated/ReadId';
import type { Refresh } from '../ipc/generated/Refresh';
import type { WindowVisibility } from '../ipc/generated/WindowVisibility';
import { type LiveReadHost, useD5LiveRead } from './live';

export interface AppsListReadOptions {
  /** The one target this read names; its key is ['live', target, 'apps']. */
  readonly target: string;
  /** The D.6 read's one wire method, as `api.appList` implements it. */
  readonly appList: (target: string, readId: ReadId) => Promise<LiveRead<AppListRow[]>>;
  /** The ONE app-unique ReadId allocator this window's owner carries; no counter is made here. */
  readonly nextReadId: () => ReadId;
  /** The existing `read_cancel`; an aborted read's id is given up through it once. */
  readonly readCancel: (readId: ReadId) => Promise<void>;
  /** Where a refused `read_cancel`'s reason goes, unmodified and unswallowed. */
  readonly onCancelError: (reason: unknown) => void;
  readonly refresh: Refresh;
  readonly live: boolean;
  readonly visibility: WindowVisibility;
  readonly pauseHidden: boolean;
}

/**
 * The Applications tab's read, as the query's own state: the same LiveRead the wire answered,
 * keyed ['live', target, 'apps']. The host is a plain memoized closure over the injected
 * methods — constructing it reads nothing and starts nothing.
 */
export function useAppsListRead({
  target,
  appList,
  nextReadId,
  readCancel,
  onCancelError,
  refresh,
  live,
  visibility,
  pauseHidden,
}: AppsListReadOptions): UseQueryResult<LiveRead<AppListRow[]>> {
  const host = useMemo<LiveReadHost<AppListRow[]>>(
    () => ({
      nextReadId,
      read: (readTarget, id) => appList(readTarget, id),
      readCancel: (id) => readCancel(id),
      onCancelError,
    }),
    [appList, nextReadId, readCancel, onCancelError],
  );
  return useD5LiveRead<AppListRow[]>({
    target,
    kind: 'apps',
    host,
    refresh,
    live,
    visibility,
    pauseHidden,
  });
}

export interface AppStatusReadOptions {
  /** The one target this read names. */
  readonly target: string;
  /**
   * The registration the drill-in opens — identity part one, its own key part:
   * ['live', target, 'app-status', registration, workload].
   */
  readonly registration: string;
  /**
   * The workload pick — identity part two, its own key part, `null` (carried as null in the
   * key) when the screen asks for the registration alone.
   */
  readonly workload: string | null;
  /** The D.6 read's second wire method, as `api.appStatus` implements it. */
  readonly appStatus: (
    target: string,
    registration: string,
    workload: string | null,
    readId: ReadId,
  ) => Promise<LiveRead<NamedRegistration>>;
  /** The ONE app-unique ReadId allocator this window's owner carries; no counter is made here. */
  readonly nextReadId: () => ReadId;
  /** The existing `read_cancel`; an aborted read's id is given up through it once. */
  readonly readCancel: (readId: ReadId) => Promise<void>;
  /** Where a refused `read_cancel`'s reason goes, unmodified and unswallowed. */
  readonly onCancelError: (reason: unknown) => void;
  readonly refresh: Refresh;
  readonly live: boolean;
  readonly visibility: WindowVisibility;
  readonly pauseHidden: boolean;
}

/**
 * One registration's drill-in read, as the query's own state: the same LiveRead the wire
 * answered, keyed ['live', target, 'app-status', registration, workload] — registration and
 * pick as separate parts, so another registration's (or pick's) cached answer is never this
 * one's, and the foundation's exact cancellation cancels exactly this identity's read. The
 * host is a plain memoized closure over the injected methods — constructing it reads nothing
 * and starts nothing.
 */
export function useAppStatusRead({
  target,
  registration,
  workload,
  appStatus,
  nextReadId,
  readCancel,
  onCancelError,
  refresh,
  live,
  visibility,
  pauseHidden,
}: AppStatusReadOptions): UseQueryResult<LiveRead<NamedRegistration>> {
  const host = useMemo<LiveReadHost<NamedRegistration>>(
    () => ({
      nextReadId,
      read: (readTarget, id) => appStatus(readTarget, registration, workload, id),
      readCancel: (id) => readCancel(id),
      onCancelError,
    }),
    [appStatus, nextReadId, readCancel, onCancelError, registration, workload],
  );
  // The foundation's identity: referentially stable while the names stand.
  const identity = useMemo(() => [registration, workload] as const, [registration, workload]);
  return useD5LiveRead<NamedRegistration>({
    target,
    kind: 'app-status',
    identity,
    host,
    refresh,
    live,
    visibility,
    pauseHidden,
  });
}
