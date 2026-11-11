// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// One unlocked Shell owner, outside Activity: the complete native Inbox and notifier state
// feed both the page and the bell. Payloadless hints request fresh snapshots. The original
// session scope and each effect registration retire independently; neither an old callback
// nor a cancellation continuation may touch the next unlock's queries. LockGate owns wiping.
import { type UseQueryResult, useQuery, useQueryClient } from '@tanstack/react-query';
import { type Dispatch, useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { WarningCircleIcon } from '../components/icons';
import { useToast } from '../components/Toast';
import { inboxList, inboxMark, inboxMarkAllRead, notifierInfo, uiErrorOf } from '../ipc/api';
import { onInboxChanged, onPulseChanged } from '../ipc/events';
import type { InboxId } from '../ipc/generated/InboxId';
import type { InboxItem } from '../ipc/generated/InboxItem';
import type { NavigationSection } from '../ipc/generated/NavigationSection';
import type { NotifierInfo } from '../ipc/generated/NotifierInfo';
import { useScope } from './scope';
import type { SessionAction, TargetTab } from './session';

export const INBOX_LIST_KEY = ['inbox-list'] as const;
export const NOTIFIER_INFO_KEY = ['notifier-info'] as const;
const KEYS = [INBOX_LIST_KEY, NOTIFIER_INFO_KEY];
type Alive = () => boolean;

async function currentRead<T>(
  signal: AbortSignal,
  alive: Alive,
  ask: () => Promise<T>,
): Promise<T> {
  const check = () => {
    signal.throwIfAborted();
    if (!alive()) throw new DOMException('The Inbox owner has ended', 'AbortError');
  };
  check();
  const value = await ask();
  check();
  return value;
}

export interface ShellInbox {
  readonly list: UseQueryResult<readonly InboxItem[]>;
  readonly notifier: UseQueryResult<NotifierInfo>;
  /** Null until a successful whole-list answer; never a filtered or optimistic count. */
  readonly unreadCount: number | null;
  /** Includes the write acknowledgement AND its read-back. */
  readonly busy: boolean;
  readonly mark: (ids: readonly InboxId[], read: boolean) => void;
  readonly markAllRead: () => void;
  readonly retry: () => void;
}

export function useShellInbox(): ShellInbox {
  const client = useQueryClient();
  const scope = useRef(useScope()).current;
  const toast = useToast();
  const owner = useRef({ active: false });
  const writing = useRef(false);
  const [busy, setBusy] = useState(false);
  const capture = useCallback((): Alive => {
    const registration = owner.current;
    return () => registration.active && !scope.gone();
  }, [scope]);

  const list = useQuery({
    queryKey: INBOX_LIST_KEY,
    queryFn: async ({ signal }) => {
      const items = await currentRead(signal, capture(), inboxList);
      if (!Array.isArray(items)) throw new Error('inbox_list answered no list of entries');
      return items;
    },
    staleTime: Infinity,
    enabled: () => capture()(),
  });
  const notifier = useQuery({
    queryKey: NOTIFIER_INFO_KEY,
    queryFn: async ({ signal }) => {
      const info = await currentRead(signal, capture(), notifierInfo);
      if (!info?.state || typeof info.state.status !== 'string' || !Array.isArray(info.targets)) {
        throw new Error('notifier_info answered no notifier state');
      }
      return info;
    },
    staleTime: Infinity,
    enabled: () => capture()(),
  });

  // Invalidation alone can keep an initial fetch's promise. Cancel first, then recheck
  // the ORIGINAL registration before touching the shared keys again.
  const fresh = useCallback(
    async (key: readonly string[], alive: Alive) => {
      if (!alive()) return;
      await client.cancelQueries({ queryKey: key, exact: true }, { revert: true });
      if (alive()) await client.refetchQueries({ queryKey: key, exact: true });
    },
    [client],
  );

  useEffect(() => {
    const registration = { active: !scope.gone() };
    owner.current = registration;
    const alive = capture();
    if (!alive()) return;
    const offs: (() => void)[] = [];
    const retire = () => {
      if (!registration.active) return;
      registration.active = false;
      for (const off of offs.splice(0)) off();
      for (const key of KEYS) void client.cancelQueries({ queryKey: key, exact: true });
    };
    const offGone = scope.onGone(retire);
    const register = (
      subscribe: (handler: () => void) => Promise<() => void>,
      key: readonly string[],
    ) => {
      subscribe(() => {
        void fresh(key, alive);
      })
        .then((off) => {
          if (!alive()) {
            off();
            return;
          }
          offs.push(off);
          // Also covers a hint missed before registration and StrictMode re-registration.
          void fresh(key, alive);
        })
        .catch((error: unknown) => {
          if (!alive()) return;
          console.error('The Inbox hint listener failed:', error);
          void fresh(key, alive);
        });
    };
    register(onInboxChanged, INBOX_LIST_KEY);
    register(onPulseChanged, NOTIFIER_INFO_KEY);
    return () => {
      offGone();
      retire();
    };
  }, [capture, client, fresh, scope]);

  const write = useCallback(
    (ask: () => Promise<void>) => {
      const alive = capture();
      if (!alive() || writing.current) return;
      writing.current = true;
      setBusy(true);
      void (async () => {
        try {
          await ask();
          await fresh(INBOX_LIST_KEY, alive);
        } catch (reason) {
          // The mark the user asked for ended refused: the report survives a lock (D.4a N5).
          if (alive())
            toast({ message: uiErrorOf(reason).message, icon: WarningCircleIcon, end: 'failed' });
        } finally {
          writing.current = false;
          if (alive()) setBusy(false);
        }
      })();
    },
    [capture, fresh, toast],
  );

  return {
    list,
    notifier,
    unreadCount: list.isSuccess ? list.data.filter((item) => !item.read).length : null,
    busy,
    mark: (ids, read) => write(() => inboxMark([...ids], read)),
    markAllRead: () => write(inboxMarkAllRead),
    retry: () => {
      const alive = capture();
      for (const key of KEYS) void fresh(key, alive);
    },
  };
}

/** Navigation uses the latest committed tab/overlay facts, never an old render's key. */
export function useInboxActions(
  dispatch: Dispatch<SessionAction>,
  tabs: readonly TargetTab[],
  blocked: boolean,
) {
  const scope = useRef(useScope()).current;
  const facts = useRef({ tabs, blocked, active: false });
  useEffect(() => {
    facts.current = { tabs, blocked, active: true };
    return () => {
      facts.current.active = false;
    };
  });
  return useMemo(
    () => ({
      showInbox: () => {
        if (scope.gone() || !facts.current.active || facts.current.blocked) return;
        dispatch({ type: 'show', view: { kind: 'inbox' } });
      },
      openEntry: (target: string, section: NavigationSection) => {
        if (scope.gone() || !facts.current.active || facts.current.blocked) return;
        const key =
          facts.current.tabs.find((tab) => tab.target === target)?.key ?? crypto.randomUUID();
        dispatch({ type: 'openTarget', target, key });
        dispatch({ type: 'navigate', key, section });
      },
    }),
    [dispatch, scope],
  );
}
