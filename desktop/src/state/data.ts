// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Data tab's live reads (D.8): every panel's read rides `useD5LiveRead` + the window's
// single `nextReadId` allocator and existing `read_cancel` path.
import type { UseQueryResult } from '@tanstack/react-query';
import { useMemo } from 'react';
import type { LiveRead } from '../ipc/generated/LiveRead';
import type { NamedSharedDatabase } from '../ipc/generated/NamedSharedDatabase';
import type { ReadId } from '../ipc/generated/ReadId';
import type { Refresh } from '../ipc/generated/Refresh';
import type { SharedDatabaseRow } from '../ipc/generated/SharedDatabaseRow';
import type { WindowVisibility } from '../ipc/generated/WindowVisibility';
import { type LiveReadHost, useD5LiveRead } from './live';

export interface DataReadShared {
  readonly target: string;
  readonly nextReadId: () => ReadId;
  readonly readCancel: (readId: ReadId) => Promise<void>;
  readonly onCancelError: (reason: unknown) => void;
  readonly refresh: Refresh;
  readonly live: boolean;
  readonly visibility: WindowVisibility;
  readonly pauseHidden: boolean;
}

export interface DataDbListReadOptions extends DataReadShared {
  readonly dataDbList: (target: string, readId: ReadId) => Promise<LiveRead<SharedDatabaseRow[]>>;
}

export function useDataDbListRead({
  target,
  dataDbList,
  nextReadId,
  readCancel,
  onCancelError,
  refresh,
  live,
  visibility,
  pauseHidden,
}: DataDbListReadOptions): UseQueryResult<LiveRead<SharedDatabaseRow[]>> {
  const host = useMemo<LiveReadHost<SharedDatabaseRow[]>>(
    () => ({
      nextReadId,
      read: (readTarget, id) => dataDbList(readTarget, id),
      readCancel: (id) => readCancel(id),
      onCancelError,
    }),
    [dataDbList, nextReadId, readCancel, onCancelError],
  );
  return useD5LiveRead<SharedDatabaseRow[]>({
    target,
    kind: 'data-db',
    host,
    refresh,
    live,
    visibility,
    pauseHidden,
  });
}

export interface DataDbStatusReadOptions extends DataReadShared {
  readonly namespace: string;
  readonly name: string;
  readonly dataDbStatus: (
    target: string,
    namespace: string,
    name: string,
    readId: ReadId,
  ) => Promise<LiveRead<NamedSharedDatabase>>;
}

export function useDataDbStatusRead({
  target,
  namespace,
  name,
  dataDbStatus,
  nextReadId,
  readCancel,
  onCancelError,
  refresh,
  live,
  visibility,
  pauseHidden,
}: DataDbStatusReadOptions): UseQueryResult<LiveRead<NamedSharedDatabase>> {
  const host = useMemo<LiveReadHost<NamedSharedDatabase>>(
    () => ({
      nextReadId,
      read: (readTarget, id) => dataDbStatus(readTarget, namespace, name, id),
      readCancel: (id) => readCancel(id),
      onCancelError,
    }),
    [dataDbStatus, namespace, name, nextReadId, readCancel, onCancelError],
  );
  const identity = useMemo(() => [namespace, name] as const, [namespace, name]);
  return useD5LiveRead<NamedSharedDatabase>({
    target,
    kind: 'data-db-status',
    identity,
    host,
    refresh,
    live,
    visibility,
    pauseHidden,
  });
}
