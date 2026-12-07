// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Approvals tab's own live reads (D.7, WI-1180): each is one `useD5LiveRead` — the list
// one per (target, 'approvals'), the exact-plan drill-in one per (target, 'plan',
// namespace, name) — mounted by the Approvals section's host alone, never a second observer
// beside the D.5 reads and never a second id allocator. The wire is injected: the frozen
// read shapes (`api.migrationPlans` / `api.migrationPlan`) plus the window's ONE read-id
// allocator (`ReadTabPreviewOwner.nextReadId`) and the existing `read_cancel` path, exactly
// the composition the D.6 hooks make. Everything else — tab, window and pause gates, the
// local abort wrapper, the cancellation on hide and on the scope's end, the late-result
// protection — is the untouched foundation (state/live.ts).
//
// The drill-in's identity carries the namespace and the plan name as SEPARATE key parts
// (null impossible — the address is the row's own), so two equal names in DIFFERENT
// namespaces are two different queries: one namespace's answer can never be shown for
// another's, and the foundation's exact cancellation cancels exactly this identity's read.
// A failed read is an answer (its reach with no report), a rejection is the query's error;
// neither is classified here.

import type { UseQueryResult } from '@tanstack/react-query';
import { useMemo } from 'react';
import type { LiveRead } from '../ipc/generated/LiveRead';
import type { MigrationPlanRow } from '../ipc/generated/MigrationPlanRow';
import type { NamedPlan } from '../ipc/generated/NamedPlan';
import type { ReadId } from '../ipc/generated/ReadId';
import type { Refresh } from '../ipc/generated/Refresh';
import type { WindowVisibility } from '../ipc/generated/WindowVisibility';
import { type LiveReadHost, useD5LiveRead } from './live';

export interface MigrationPlansReadOptions {
  /** The one target this read names; its key is ['live', target, 'approvals']. */
  readonly target: string;
  /** The D.7 list's one wire method, as `api.migrationPlans` implements it. */
  readonly migrationPlans: (
    target: string,
    readId: ReadId,
  ) => Promise<LiveRead<MigrationPlanRow[]>>;
  /** The ONE read-id allocator this window's owner carries; no counter is made here. */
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
 * The Approvals list's read, as the query's own state: the same LiveRead the wire
 * answered, keyed ['live', target, 'approvals'] — one owner per target, the section's
 * singleton. The host is a plain memoized closure over the injected methods —
 * constructing it reads nothing and starts nothing.
 */
export function useMigrationPlansRead({
  target,
  migrationPlans,
  nextReadId,
  readCancel,
  onCancelError,
  refresh,
  live,
  visibility,
  pauseHidden,
}: MigrationPlansReadOptions): UseQueryResult<LiveRead<MigrationPlanRow[]>> {
  const host = useMemo<LiveReadHost<MigrationPlanRow[]>>(
    () => ({
      nextReadId,
      read: (readTarget, id) => migrationPlans(readTarget, id),
      readCancel: (id) => readCancel(id),
      onCancelError,
    }),
    [migrationPlans, nextReadId, readCancel, onCancelError],
  );
  return useD5LiveRead<MigrationPlanRow[]>({
    target,
    kind: 'approvals',
    host,
    refresh,
    live,
    visibility,
    pauseHidden,
  });
}

export interface MigrationPlanReadOptions {
  /** The one target this read names. */
  readonly target: string;
  /**
   * The exact namespace the list row carried — identity part one, its own key part.
   * Two equal names in different namespaces are two different queries by
   * construction.
   */
  readonly namespace: string;
  /** The exact plan name the row carried — identity part two. */
  readonly name: string;
  /** The D.7 drill-in's one wire method, as `api.migrationPlan` implements it. */
  readonly migrationPlan: (
    target: string,
    namespace: string,
    name: string,
    readId: ReadId,
  ) => Promise<LiveRead<NamedPlan>>;
  /** The ONE read-id allocator this window's owner carries; no counter is made here. */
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
 * One exact plan's drill-in read, as the query's own state: the same LiveRead the wire
 * answered, keyed ['live', target, 'plan', namespace, name] — namespace and name as
 * separate parts, so one address's cached answer is never another's and the
 * foundation's exact cancellation cancels exactly this identity's read. A row that
 * navigated away (or a target switch) unmounts the read: its hiding cancels its own
 * in-flight read exactly, and a late answer can never land under a new address.
 */
export function useMigrationPlanRead({
  target,
  namespace,
  name,
  migrationPlan,
  nextReadId,
  readCancel,
  onCancelError,
  refresh,
  live,
  visibility,
  pauseHidden,
}: MigrationPlanReadOptions): UseQueryResult<LiveRead<NamedPlan>> {
  const host = useMemo<LiveReadHost<NamedPlan>>(
    () => ({
      nextReadId,
      read: (readTarget, id) => migrationPlan(readTarget, namespace, name, id),
      readCancel: (id) => readCancel(id),
      onCancelError,
    }),
    [migrationPlan, nextReadId, readCancel, onCancelError, namespace, name],
  );
  // The foundation's identity: referentially stable while the address stands.
  const identity = useMemo(() => [namespace, name] as const, [namespace, name]);
  return useD5LiveRead<NamedPlan>({
    target,
    kind: 'plan',
    identity,
    host,
    refresh,
    live,
    visibility,
    pauseHidden,
  });
}
