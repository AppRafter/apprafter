// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Data tab's live reads (D.8): every panel's read rides `useD5LiveRead` + the window's
// single `nextReadId` allocator and existing `read_cancel` path.
import type { UseQueryResult } from '@tanstack/react-query';
import { useMemo } from 'react';
import type { LiveRead } from '../ipc/generated/LiveRead';
import type { NamedSharedDatabase } from '../ipc/generated/NamedSharedDatabase';
import type { NamedSharedVolume } from '../ipc/generated/NamedSharedVolume';
import type { NamedSourceCredential } from '../ipc/generated/NamedSourceCredential';
import type { ReadId } from '../ipc/generated/ReadId';
import type { Refresh } from '../ipc/generated/Refresh';
import type { SealedSecretRow } from '../ipc/generated/SealedSecretRow';
import type { SharedDatabaseRow } from '../ipc/generated/SharedDatabaseRow';
import type { SharedVolumeRow } from '../ipc/generated/SharedVolumeRow';
import type { SourceCredentialRow } from '../ipc/generated/SourceCredentialRow';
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
  readonly namespace?: string | null;
  readonly dataDbList: (
    target: string,
    readId: ReadId,
    namespace?: string | null,
  ) => Promise<LiveRead<SharedDatabaseRow[]>>;
}

export function useDataDbListRead({
  target,
  namespace,
  dataDbList,
  nextReadId,
  readCancel,
  onCancelError,
  refresh,
  live,
  visibility,
  pauseHidden,
}: DataDbListReadOptions): UseQueryResult<LiveRead<SharedDatabaseRow[]>> {
  const scopeNs = namespace?.trim() || null;
  const host = useMemo<LiveReadHost<SharedDatabaseRow[]>>(
    () => ({
      nextReadId,
      read: (readTarget, id) => dataDbList(readTarget, id, scopeNs),
      readCancel: (id) => readCancel(id),
      onCancelError,
    }),
    [dataDbList, scopeNs, nextReadId, readCancel, onCancelError],
  );
  const identity = useMemo(() => (scopeNs === null ? undefined : ([scopeNs] as const)), [scopeNs]);
  return useD5LiveRead<SharedDatabaseRow[]>({
    target,
    kind: 'data-db',
    ...(identity === undefined ? {} : { identity }),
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

export interface DataVolumeListReadOptions extends DataReadShared {
  readonly namespace?: string | null;
  readonly dataVolumeList: (
    target: string,
    readId: ReadId,
    namespace?: string | null,
  ) => Promise<LiveRead<SharedVolumeRow[]>>;
}

export function useDataVolumeListRead({
  target,
  namespace,
  dataVolumeList,
  nextReadId,
  readCancel,
  onCancelError,
  refresh,
  live,
  visibility,
  pauseHidden,
}: DataVolumeListReadOptions): UseQueryResult<LiveRead<SharedVolumeRow[]>> {
  const scopeNs = namespace?.trim() || null;
  const host = useMemo<LiveReadHost<SharedVolumeRow[]>>(
    () => ({
      nextReadId,
      read: (readTarget, id) => dataVolumeList(readTarget, id, scopeNs),
      readCancel: (id) => readCancel(id),
      onCancelError,
    }),
    [dataVolumeList, scopeNs, nextReadId, readCancel, onCancelError],
  );
  const identity = useMemo(() => (scopeNs === null ? undefined : ([scopeNs] as const)), [scopeNs]);
  return useD5LiveRead<SharedVolumeRow[]>({
    target,
    kind: 'data-volume',
    ...(identity === undefined ? {} : { identity }),
    host,
    refresh,
    live,
    visibility,
    pauseHidden,
  });
}

export interface DataVolumeStatusReadOptions extends DataReadShared {
  readonly namespace: string;
  readonly name: string;
  readonly dataVolumeStatus: (
    target: string,
    namespace: string,
    name: string,
    readId: ReadId,
  ) => Promise<LiveRead<NamedSharedVolume>>;
}

export function useDataVolumeStatusRead({
  target,
  namespace,
  name,
  dataVolumeStatus,
  nextReadId,
  readCancel,
  onCancelError,
  refresh,
  live,
  visibility,
  pauseHidden,
}: DataVolumeStatusReadOptions): UseQueryResult<LiveRead<NamedSharedVolume>> {
  const host = useMemo<LiveReadHost<NamedSharedVolume>>(
    () => ({
      nextReadId,
      read: (readTarget, id) => dataVolumeStatus(readTarget, namespace, name, id),
      readCancel: (id) => readCancel(id),
      onCancelError,
    }),
    [dataVolumeStatus, namespace, name, nextReadId, readCancel, onCancelError],
  );
  const identity = useMemo(() => [namespace, name] as const, [namespace, name]);
  return useD5LiveRead<NamedSharedVolume>({
    target,
    kind: 'data-volume-status',
    identity,
    host,
    refresh,
    live,
    visibility,
    pauseHidden,
  });
}

export interface DataSecretListReadOptions extends DataReadShared {
  readonly namespace?: string | null;
  readonly dataSecretList: (
    target: string,
    readId: ReadId,
    namespace?: string | null,
  ) => Promise<LiveRead<SealedSecretRow[]>>;
}

export function useDataSecretListRead({
  target,
  namespace,
  dataSecretList,
  nextReadId,
  readCancel,
  onCancelError,
  refresh,
  live,
  visibility,
  pauseHidden,
}: DataSecretListReadOptions): UseQueryResult<LiveRead<SealedSecretRow[]>> {
  const scopeNs = namespace?.trim() || null;
  const host = useMemo<LiveReadHost<SealedSecretRow[]>>(
    () => ({
      nextReadId,
      read: (readTarget, id) => dataSecretList(readTarget, id, scopeNs),
      readCancel: (id) => readCancel(id),
      onCancelError,
    }),
    [dataSecretList, scopeNs, nextReadId, readCancel, onCancelError],
  );
  const identity = useMemo(() => (scopeNs === null ? undefined : ([scopeNs] as const)), [scopeNs]);
  return useD5LiveRead<SealedSecretRow[]>({
    target,
    kind: 'data-secret',
    ...(identity === undefined ? {} : { identity }),
    host,
    refresh,
    live,
    visibility,
    pauseHidden,
  });
}

export interface DataRepoCredsListReadOptions extends DataReadShared {
  readonly dataRepoCredsList: (
    target: string,
    readId: ReadId,
  ) => Promise<LiveRead<SourceCredentialRow[]>>;
}

export function useDataRepoCredsListRead({
  target,
  dataRepoCredsList,
  nextReadId,
  readCancel,
  onCancelError,
  refresh,
  live,
  visibility,
  pauseHidden,
}: DataRepoCredsListReadOptions): UseQueryResult<LiveRead<SourceCredentialRow[]>> {
  const host = useMemo<LiveReadHost<SourceCredentialRow[]>>(
    () => ({
      nextReadId,
      read: (readTarget, id) => dataRepoCredsList(readTarget, id),
      readCancel: (id) => readCancel(id),
      onCancelError,
    }),
    [dataRepoCredsList, nextReadId, readCancel, onCancelError],
  );
  return useD5LiveRead<SourceCredentialRow[]>({
    target,
    kind: 'data-repo-creds',
    host,
    refresh,
    live,
    visibility,
    pauseHidden,
  });
}

export interface DataRepoCredsShowReadOptions extends DataReadShared {
  readonly name: string;
  readonly dataRepoCredsShow: (
    target: string,
    name: string,
    readId: ReadId,
  ) => Promise<LiveRead<NamedSourceCredential>>;
}

export function useDataRepoCredsShowRead({
  target,
  name,
  dataRepoCredsShow,
  nextReadId,
  readCancel,
  onCancelError,
  refresh,
  live,
  visibility,
  pauseHidden,
}: DataRepoCredsShowReadOptions): UseQueryResult<LiveRead<NamedSourceCredential>> {
  const host = useMemo<LiveReadHost<NamedSourceCredential>>(
    () => ({
      nextReadId,
      read: (readTarget, id) => dataRepoCredsShow(readTarget, name, id),
      readCancel: (id) => readCancel(id),
      onCancelError,
    }),
    [dataRepoCredsShow, name, nextReadId, readCancel, onCancelError],
  );
  const identity = useMemo(() => [name] as const, [name]);
  return useD5LiveRead<NamedSourceCredential>({
    target,
    kind: 'data-repo-creds-detail',
    identity,
    host,
    refresh,
    live,
    visibility,
    pauseHidden,
  });
}
