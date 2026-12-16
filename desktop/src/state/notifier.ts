// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The per-target notification switch's state (WI-819): a read-only look at
// the Shell-owned notifier query (state/inbox's NOTIFIER_INFO_KEY,
// refreshed by the pulse hints — no second listener, no poller, no fetcher
// of its own) plus the write: the native `notifier_set_target` ack AND a
// fresh read-back of the SAME query, one write at a time, with no
// optimistic flip — the switch shows the producer's published pulse only.
//
// The read is a passive subscription to the query cache, never a query
// observer: it carries no query function and writes no options, so it can
// never become the shared entry's owner, never start a fetch, and never
// leave a retired leaf's callback on the shared key — every fetch the
// query ever runs stays the Shell observer's session-guarded one. With no
// answer yet it is honestly pending; the Shell's owner fetches, and its
// hints refresh the entry. The write is anchored to THIS mount: its
// registration ends with the leaf (a tab close retires it) or with the
// session (a lock ends it), so a late ack, error or read-back touches
// nothing. The read-back is the inbox's own cancel/refetch race pattern
// (cancel first, then recheck), so a racing hint can never revert it.
import { hashKey, type QueryClient, useQueryClient } from '@tanstack/react-query';
import { useCallback, useEffect, useRef, useState, useSyncExternalStore } from 'react';
import { WarningCircleIcon } from '../components/icons';
import { useToast } from '../components/Toast';
import { notifierSetTarget, uiErrorOf } from '../ipc/api';
import type { NotifierInfo } from '../ipc/generated/NotifierInfo';
import { NOTIFIER_INFO_KEY } from './inbox';
import { useScope } from './scope';

type Alive = () => boolean;

/** The one honest sentence when the read-back does not show the saved value. */
const UNCONFIRMED = 'The change was saved but the notifier did not confirm it yet.';

/** The same cancel/refetch race pattern the inbox's refreshes use. */
async function fresh(client: QueryClient, key: readonly string[], alive: Alive): Promise<void> {
  if (!alive()) return;
  await client.cancelQueries({ queryKey: key, exact: true }, { revert: true });
  if (alive()) await client.refetchQueries({ queryKey: key, exact: true });
}

/** The notifier answer, read from the Shell-owned cache entry only. */
export interface NotifierRead {
  readonly data: NotifierInfo | undefined;
  readonly error: Error | null;
  /** No answer yet — reading, honestly, never a default. */
  readonly isPending: boolean;
  readonly isError: boolean;
}

export interface TargetNotificationsState {
  /** The Shell-owned notifier answer, read only. */
  readonly state: NotifierRead;
  /** The ack AND its read-back are in flight: the switch waits. */
  readonly busy: boolean;
  /** Saves one preference; the producer's answer decides what shows. */
  readonly setEnabled: (target: string, enabled: boolean) => void;
  /** Re-reads the same Shell-owned query. */
  readonly retry: () => void;
}

export function useTargetNotifications(): TargetNotificationsState {
  const client = useQueryClient();
  const scope = useRef(useScope()).current;
  const toast = useToast();
  const owner = useRef({ active: false });
  const writing = useRef(false);
  const [busy, setBusy] = useState(false);
  // The write belongs to this mount and its session: a closed tab or an
  // ended session retires it — no late step of it runs again.
  const alive = useCallback((): boolean => owner.current.active && !scope.gone(), [scope]);
  useEffect(() => {
    const registration = { active: !scope.gone() };
    owner.current = registration;
    return () => {
      registration.active = false;
    };
  }, [scope]);

  // The passive subscription: the entry's own state object is the snapshot —
  // stable between updates, replaced on every real change of this key only.
  // The notice is delivered off the render phase (a query can be added by
  // the Shell's observer mid-render; the leaf only re-reads after it), and
  // an unmount clears whatever is still queued.
  const cache = client.getQueryCache();
  const key = NOTIFIER_INFO_KEY;
  const subscribe = useCallback(
    (onChange: () => void) => {
      const hash = hashKey(key);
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
    [cache],
  );
  const queryState = useSyncExternalStore(
    subscribe,
    () => cache.find({ queryKey: key })?.state ?? null,
    () => null,
  );
  const state: NotifierRead = {
    data: queryState?.data as NotifierInfo | undefined,
    error: queryState?.error ?? null,
    isPending: queryState === null || queryState.status === 'pending',
    isError: queryState?.status === 'error',
  };

  const setEnabled = useCallback(
    (target: string, enabled: boolean) => {
      if (!alive() || writing.current) return;
      writing.current = true;
      setBusy(true);
      void (async () => {
        try {
          await notifierSetTarget(target, enabled);
          await fresh(client, NOTIFIER_INFO_KEY, alive);
          if (!alive()) return;
          const pulse = client
            .getQueryData<NotifierInfo>(NOTIFIER_INFO_KEY)
            ?.targets.find((row) => row.target === target);
          if (pulse?.enabled !== enabled) {
            // The save ended, unconfirmed: the report survives a lock (D.4a N5).
            toast({ message: UNCONFIRMED, icon: WarningCircleIcon, end: 'done' });
          }
        } catch (reason) {
          // The save the user asked for ended refused: the report survives a lock (D.4a N5).
          if (alive())
            toast({ message: uiErrorOf(reason).message, icon: WarningCircleIcon, end: 'failed' });
        } finally {
          writing.current = false;
          if (alive()) setBusy(false);
        }
      })();
    },
    [alive, client, toast],
  );

  const retry = useCallback(() => {
    // A refused retry leaves the entry's own error showing — the honest
    // refusal is already on the row; nothing is swallowed silently here.
    fresh(client, NOTIFIER_INFO_KEY, alive).catch(() => {});
  }, [alive, client]);

  return { state, busy, setEnabled, retry };
}
