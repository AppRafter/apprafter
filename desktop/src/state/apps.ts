// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Applications tab's own live reads (WI-1054, WI-1058; WI-1158): each is one
// `useD5LiveRead` — the list one per (target, 'apps', scope), the drill-in one per
// (target, 'app-status', registration, workload pick, scope) — mounted by the Apps
// section's host alone — never a second observer beside the D.5 reads and never a second
// id allocator. The wire is injected: the frozen `D6Api['appList']`/`D6Api['appStatus']`
// shapes plus the window's ONE app-unique ReadId allocator
// (`ReadTabPreviewOwner.nextReadId`) and the existing `read_cancel` path, exactly the
// composition `useD5ReadTab` makes for its three kinds. Everything else — scope, tab,
// window and pause gates, the local abort wrapper, the cancellation on hide and on the
// scope's end, the late-result protection — is the untouched foundation (state/live.ts).
// The list's READ scope is part of the query identity (WI-1158): the canonical scope
// parts ride the key after the kind (and after the drill-in's registration and pick), so
// one scope's cached answer is never another's, and the foundation's exact cancellation
// cancels the old key's in-flight read when the page switches scope mid-flight — a
// coalesced or cached answer can never cross scopes. The drill-in's identity carries the
// registration, the workload pick (null included) and the SAME scope as separate key
// parts, so one registration's answer can never be another's and a details read always
// runs under the visibility its list row was surfaced under. A failed read is an answer
// (its reach with no report), a rejection is the query's error; neither is classified
// here.

import type { UseQueryResult } from '@tanstack/react-query';
import { useMemo } from 'react';
import type { AppListRow } from '../ipc/generated/AppListRow';
import type { LiveRead } from '../ipc/generated/LiveRead';
import type { NamedRegistration } from '../ipc/generated/NamedRegistration';
import type { ReadId } from '../ipc/generated/ReadId';
import type { Refresh } from '../ipc/generated/Refresh';
import type { WindowVisibility } from '../ipc/generated/WindowVisibility';
import { type LiveReadHost, useD5LiveRead } from './live';

/** The Applications list's READ scope (WI-1158), as the page carries it: the AppProject
 *  allow-list, whether it is dropped for every AppProject, and whether the
 *  managed-by label filter is dropped with it. Read scope only — it selects what the
 *  list and the drill-in read, never what a write may touch. */
export interface AppListScope {
  /** The AppProject the rows are filtered to; unused while `allProjects` is set. */
  readonly project: string;
  /** Drop the project filter: every AppProject (the CLI's `--all-projects`). */
  readonly allProjects: boolean;
  /** Drop the managed-label filter: unmanaged Applications included (the CLI's
   *  `--all-managed`). Such rows read read-only; nothing else widens. */
  readonly allManaged: boolean;
}

/** The read `apprafter app list` runs, and the one visibility every write path
 *  verifies: AppProject `apps`, apprafter-managed registrations only. */
export const DEFAULT_APP_LIST_SCOPE: AppListScope = {
  project: 'apps',
  allProjects: false,
  allManaged: false,
};

/**
 * The canonical scope parts (WI-1158), mirroring Rust's `AppListScope::new`: the
 * project is trimmed, a blank project is the default `apps`, and while `allProjects`
 * drops the filter the project it ignores is pinned to the default — so two spellings
 * of one visibility are one identity (one cached read, one coalesced run), and two
 * different visibilities are never one. The parts are the query key's own scope
 * halves, strings the key carries verbatim.
 */
export function appListScopeParts(scope: AppListScope): readonly (string | null)[] {
  const project =
    scope.allProjects || scope.project.trim() === ''
      ? DEFAULT_APP_LIST_SCOPE.project
      : scope.project.trim();
  return [
    scope.allProjects ? 'all-projects' : `project:${project}`,
    scope.allManaged ? 'all-managed' : 'managed',
  ];
}

export interface AppsListReadOptions {
  /** The one target this read names; its key is ['live', target, 'apps', …scope]. */
  readonly target: string;
  /** The read scope (WI-1158): part of the query's identity, sent on the wire. */
  readonly scope: AppListScope;
  /** The D.6 read's one wire method, as `api.appList` implements it. */
  readonly appList: (
    target: string,
    project: string | undefined,
    allProjects: boolean | undefined,
    allManaged: boolean | undefined,
    readId: ReadId,
  ) => Promise<LiveRead<AppListRow[]>>;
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
 * The Applications tab's read, as the query's own state: the same LiveRead the wire
 * answered, keyed ['live', target, 'apps', …scope] — the scope parts after the kind,
 * so switching scope changes the identity: the new scope reads anew, and the
 * foundation's exact cancellation gives the old key's in-flight read up instead of
 * letting its answer land under the new scope. The host is a plain memoized closure
 * over the injected methods — constructing it reads nothing and starts nothing.
 */
export function useAppsListRead({
  target,
  scope,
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
      read: (readTarget, id) =>
        appList(readTarget, scope.project, scope.allProjects, scope.allManaged, id),
      readCancel: (id) => readCancel(id),
      onCancelError,
    }),
    [appList, nextReadId, readCancel, onCancelError, scope],
  );
  // The scope IS the rest of the identity (WI-1158): referentially stable while the
  // canonical parts stand, so a re-spelled but equal scope keeps its cached answer.
  const identity = useMemo(() => appListScopeParts(scope), [scope]);
  return useD5LiveRead<AppListRow[]>({
    target,
    kind: 'apps',
    identity,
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
   * The registration the drill-in opens — identity part one, its own key part.
   */
  readonly registration: string;
  /**
   * The workload pick — identity part two, its own key part, `null` (carried as null in the
   * key) when the screen asks for the registration alone.
   */
  readonly workload: string | null;
  /**
   * The read scope the row was surfaced under (WI-1158) — identity part three: the
   * drill-in runs under the SAME visibility its list did, never another scope's.
   */
  readonly scope: AppListScope;
  /** The D.6 read's second wire method, as `api.appStatus` implements it. */
  readonly appStatus: (
    target: string,
    registration: string,
    workload: string | null,
    project: string | undefined,
    allProjects: boolean | undefined,
    allManaged: boolean | undefined,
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
 * answered, keyed ['live', target, 'app-status', registration, workload, …scope] —
 * registration, pick and the list's own scope as separate parts, so another
 * registration's (or pick's, or scope's) cached answer is never this one's, and the
 * foundation's exact cancellation cancels exactly this identity's read. The host is a
 * plain memoized closure over the injected methods — constructing it reads nothing and
 * starts nothing.
 */
export function useAppStatusRead({
  target,
  registration,
  workload,
  scope,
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
      read: (readTarget, id) =>
        appStatus(
          readTarget,
          registration,
          workload,
          scope.project,
          scope.allProjects,
          scope.allManaged,
          id,
        ),
      readCancel: (id) => readCancel(id),
      onCancelError,
    }),
    [appStatus, nextReadId, readCancel, onCancelError, registration, workload, scope],
  );
  // The foundation's identity: referentially stable while the names stand.
  const identity = useMemo(
    () => [registration, workload, ...appListScopeParts(scope)] as const,
    [registration, workload, scope],
  );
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
