// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Backups live read hook (`backup status` — D.11 / WI-1207),
// coalesced through the tab's readId allocator and cancel path.
import type { UseQueryResult } from '@tanstack/react-query';
import { useMemo } from 'react';
import { backupStatus, readCancel } from '../ipc/api';
import type { BackupStatusReport } from '../ipc/generated/BackupStatusReport';
import type { LiveRead } from '../ipc/generated/LiveRead';
import type { ReadId } from '../ipc/generated/ReadId';
import type { Refresh } from '../ipc/generated/Refresh';
import type { WindowVisibility } from '../ipc/generated/WindowVisibility';
import { type LiveReadHost, useD5LiveRead } from './live';

export interface BackupReadShared {
  readonly target: string;
  readonly nextReadId: () => ReadId;
  readonly onCancelError: (reason: unknown) => void;
  readonly refresh: Refresh;
  readonly live: boolean;
  readonly visibility: WindowVisibility;
  readonly pauseHidden: boolean;
}

export function useBackupStatusRead({
  target,
  nextReadId,
  onCancelError,
  refresh,
  live,
  visibility,
  pauseHidden,
  readStatus = backupStatus,
  cancelRead = readCancel,
}: BackupReadShared & {
  readonly readStatus?: (target: string, readId: ReadId) => Promise<LiveRead<BackupStatusReport>>;
  readonly cancelRead?: (readId: ReadId) => Promise<void>;
}): UseQueryResult<LiveRead<BackupStatusReport>> {
  const host = useMemo<LiveReadHost<BackupStatusReport>>(
    () => ({
      nextReadId,
      read: (t, id) => readStatus(t, id),
      readCancel: (id) => cancelRead(id),
      onCancelError,
    }),
    [readStatus, nextReadId, cancelRead, onCancelError],
  );
  return useD5LiveRead<BackupStatusReport>({
    target,
    kind: 'backup-status',
    host,
    refresh,
    live,
    visibility,
    pauseHidden,
  });
}
