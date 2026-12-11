// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Security page's view of a key change: it looks again at a key change that has not
// finished, and says which operation the key buttons wait for.
import { useQueryClient } from '@tanstack/react-query';
import { useEffect } from 'react';
import type { OpId } from '../ipc/generated/OpId';
import type { OpView } from '../ipc/operations';
import { PANEL_POLL_MS } from './keyChangeText';
import { rereadLock } from './lockInfo';

/**
 * While `active` — the page shows a key change that has not finished — `app_info` and
 * `lock_info` are read again every `every` ms so a stopped or finished process updates
 * without guessing.
 */
export function useKeyChangePoll(active: boolean, every: number = PANEL_POLL_MS): void {
  const client = useQueryClient();
  useEffect(() => {
    if (!active) return;
    const timer = setInterval(() => rereadLock(client), every);
    return () => clearInterval(timer);
  }, [active, every, client]);
}

/**
 * Title of the running operation that Replace keys… and New recovery key… wait for, or `null`
 * when none is running.
 */
export function runningTitle(operations: ReadonlyMap<OpId, OpView>): string | null {
  for (const op of operations.values()) {
    if (op.summary?.state === 'running') return op.summary.title;
  }
  return null;
}
