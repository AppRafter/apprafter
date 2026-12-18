// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Shell's Inbox owner (WI-815) over the real typed API and the mock IPC seam: the count is
// the producer's whole-list word; a hint is a FRESH read even while the initial read is pending;
// a refused read leaves the count unknown; a write waits for the ack and then the read-back;
// a refused write toasts and keeps the producer's state; a scope that has ended retires hints
// and writes. Deterministic by held promises, never by the clock (GOTCHA-332).
import { afterEach, beforeEach, describe, expect, test } from 'bun:test';
import { QueryClientProvider } from '@tanstack/react-query';
import { emit } from '@tauri-apps/api/event';
import { clearMocks, mockIPC, mockWindows } from '@tauri-apps/api/mocks';
import { act, cleanup, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { ToastProvider, ToastViewport } from '../components/Toast';
import { INBOX_CHANGED } from '../ipc/generated/events';
import type { InboxId } from '../ipc/generated/InboxId';
import type { InboxItem } from '../ipc/generated/InboxItem';
import type { NotifierInfo } from '../ipc/generated/NotifierInfo';
import { resetLifecycle, sessionLocked } from '../ipc/lifecycle';
import { settleIpc } from '../test/settle';
import { type ShellInbox, useShellInbox } from './inbox';
import { dropUnlockedData } from './lock';
import { createQueryClient } from './queryClient';

const item = (id: string, read: boolean): InboxItem => ({
  id,
  at: 1_700_000_000_000,
  target: 'prod-eu',
  kind: 'update',
  title: id,
  body: '',
  read,
  section: 'platform',
  afterGap: null,
});

/** The refusal the mock answers where the test says so, shaped as the wire's UiError. */
const REFUSAL = {
  code: 'apprafter::desktop::locked',
  message: 'the store refused this ask',
  help: null,
  causes: [],
  fields: {},
};

let items: InboxItem[];
let notifierInfo: NotifierInfo;
let calls: string[];
let markCalls: { ids: InboxId[]; read: boolean }[];
let failList: boolean;
let failMark: boolean;
let holdMark = false;
let releaseMark: (() => void) | null = null;
let holdList = false;
let releaseList: (() => void) | null = null;

beforeEach(() => {
  resetLifecycle();
  items = [item('a', false), item('b', true), item('c', false)];
  notifierInfo = { state: { status: 'running' }, targets: [] };
  calls = [];
  markCalls = [];
  failList = false;
  failMark = false;
  holdMark = false;
  releaseMark = null;
  holdList = false;
  releaseList = null;
  mockWindows('main');
  mockIPC(
    (cmd, args) => {
      calls.push(cmd);
      if (cmd === 'inbox_list') {
        if (failList) return Promise.reject({ ...REFUSAL });
        if (holdList)
          return new Promise<InboxItem[]>((resolve) => {
            const snapshot = structuredClone(items);
            releaseList = () => resolve(snapshot);
          });
        return items.map((entry) => structuredClone(entry));
      }
      if (cmd === 'notifier_info') {
        if (failList) return Promise.reject({ ...REFUSAL });
        return structuredClone(notifierInfo);
      }
      if (cmd === 'inbox_mark') {
        const { ids, read } = (args ?? {}) as { ids?: InboxId[]; read?: boolean };
        markCalls.push({ ids: ids ?? [], read: Boolean(read) });
        if (failMark) return Promise.reject({ ...REFUSAL });
        for (const entry of items) if ((ids ?? []).includes(entry.id)) entry.read = Boolean(read);
        if (holdMark) {
          return new Promise<null>((resolve) => {
            releaseMark = () => resolve(null);
          });
        }
        return null;
      }
      if (cmd === 'inbox_mark_all_read') {
        markCalls.push({ ids: [], read: true });
        if (failMark) return Promise.reject({ ...REFUSAL });
        for (const entry of items) entry.read = true;
        return null;
      }
      if (cmd === 'plugin:window|is_maximized') return false;
      return null;
    },
    { shouldMockEvents: true },
  );
});

afterEach(async () => {
  cleanup();
  await settleIpc();
  resetLifecycle();
  clearMocks();
});

let latest: ShellInbox | undefined;

function Probe() {
  latest = useShellInbox();
  return (
    <div>
      <span data-count={String(latest.unreadCount)} data-busy={String(latest.busy)} />
      <button type="button" onClick={() => latest?.mark(['a'], true)}>
        mark a read
      </button>
      <button type="button" onClick={() => latest?.markAllRead()}>
        mark all
      </button>
      <button type="button" onClick={() => latest?.retry()}>
        retry
      </button>
    </div>
  );
}

function mount(client = createQueryClient()) {
  render(
    <QueryClientProvider client={client}>
      <ToastProvider>
        <Probe />
        <ToastViewport />
      </ToastProvider>
    </QueryClientProvider>,
  );
  return userEvent.setup();
}

const count = () => latest?.unreadCount;
const lists = () => calls.filter((cmd) => cmd === 'inbox_list').length;
const settle = () => act(() => new Promise((resolve) => setTimeout(resolve, 0)));

describe('useShellInbox', () => {
  test('the count is the unread total over the WHOLE list; busy holds ack and read-back', async () => {
    const user = mount();
    await waitFor(() => expect(count()).toBe(2));
    holdMark = true;
    holdList = true;
    await user.click(screen.getByRole('button', { name: 'mark a read' }));
    // The ack is in flight: busy, and the page's word is still the producer's.
    expect(latest?.busy).toBe(true);
    expect(count()).toBe(2);
    releaseMark?.();
    await waitFor(() => expect(releaseList).not.toBeNull());
    expect(latest?.busy).toBe(true);
    expect(count()).toBe(2);
    releaseList?.();
    // The ack lands, the read-back runs, and busy holds until it is done.
    await waitFor(() => expect(count()).toBe(1));
    await waitFor(() => expect(latest?.busy).toBe(false));
    const markAt = calls.indexOf('inbox_mark');
    expect(markAt).toBeGreaterThanOrEqual(0);
    expect(calls.indexOf('inbox_list', markAt)).toBeGreaterThan(markAt);
    expect(markCalls).toEqual([{ ids: ['a'], read: true }]);
  });

  test('mark all read answers explicitly, then the read-back confirms the zero', async () => {
    const user = mount();
    await waitFor(() => expect(count()).toBe(2));
    await user.click(screen.getByRole('button', { name: 'mark all' }));
    await waitFor(() => expect(count()).toBe(0));
    expect(markCalls).toEqual([{ ids: [], read: true }]);
  });

  test('a refused read leaves the count unknown and the queries in error, never stale', async () => {
    failList = true;
    mount();
    await waitFor(() => expect(latest?.list.isError).toBe(true));
    expect(count()).toBeNull();
    expect(latest?.notifier.isError).toBe(true);
  });

  test('a refused hint-triggered refetch drops the stale confirmed count to unknown', async () => {
    mount();
    await waitFor(() => expect(count()).toBe(2));
    failList = true;
    await act(async () => {
      await emit(INBOX_CHANGED, null);
    });
    await waitFor(() => expect(latest?.list.isError).toBe(true));
    expect(count()).toBeNull();
  });

  test('a hint while the initial read is pending triggers a FRESH read that wins', async () => {
    clearMocks();
    mockWindows('main');
    const answers: Array<(value: InboxItem[]) => void> = [];
    const asked: string[] = [];
    mockIPC(
      (cmd) => {
        asked.push(cmd);
        if (cmd === 'inbox_list') {
          return new Promise<InboxItem[]>((resolve) => {
            answers.push(resolve);
          });
        }
        if (cmd === 'notifier_info') return structuredClone(notifierInfo);
        if (cmd === 'plugin:window|is_maximized') return false;
        return null;
      },
      { shouldMockEvents: true },
    );
    mount();
    // The initial read begins after listener registration. The hint must replace its
    // still-pending promise, not wait for that older snapshot.
    await waitFor(() => expect(answers.length).toBe(1));
    await act(async () => {
      await emit(INBOX_CHANGED, null);
    });
    await waitFor(() => expect(answers.length).toBe(2));
    const stale = [item('a', false), item('b', true), item('c', false)];
    const fresh = [...stale, item('d', false), item('e', false)];
    const [older, newer] = answers;
    if (older === undefined || newer === undefined) throw new Error('two reads must be pending');
    await act(async () => {
      newer(fresh);
    });
    await waitFor(() => expect(count()).toBe(4));
    await act(async () => {
      older(stale);
    });
    expect(count()).toBe(4);
    expect(latest?.list.data?.map((entry) => entry.id)).toEqual(['a', 'b', 'c', 'd', 'e']);
    expect(asked.filter((cmd) => cmd === 'inbox_list')).toHaveLength(2);
  });

  test('a refused write toasts, keeps the producer state and asks for no read-back', async () => {
    const user = mount();
    await waitFor(() => expect(count()).toBe(2));
    const before = lists();
    failMark = true;
    await user.click(screen.getByRole('button', { name: 'mark a read' }));
    expect(await screen.findByText('the store refused this ask')).toBeDefined();
    await settle();
    expect(count()).toBe(2);
    expect(lists()).toBe(before);
    expect(markCalls).toEqual([{ ids: ['a'], read: true }]);
  });

  test('a scope that has ended retires hints and writes into no later unlock', async () => {
    const user = mount();
    await waitFor(() => expect(count()).toBe(2));
    sessionLocked();
    const readAsks = lists();
    const markAsks = calls.filter((cmd) => cmd === 'inbox_mark').length;
    await act(async () => {
      await emit(INBOX_CHANGED, null);
    });
    await settle();
    await user.click(screen.getByRole('button', { name: 'mark a read' }));
    await settle();
    expect(lists()).toBe(readAsks);
    expect(calls.filter((cmd) => cmd === 'inbox_mark')).toHaveLength(markAsks);
  });

  test('the retry reads the list again and the count stays the producer word', async () => {
    const user = mount();
    await waitFor(() => expect(count()).toBe(2));
    const before = lists();
    await user.click(screen.getByRole('button', { name: 'retry' }));
    await waitFor(() => expect(lists()).toBeGreaterThan(before));
    expect(count()).toBe(2);
  });

  test('retained Retry and write callbacks cannot follow a scope into the next unlock', async () => {
    mount();
    await waitFor(() => expect(count()).toBe(2));
    const old = latest;
    if (!old) throw new Error('the owner must exist');
    await act(async () => {
      sessionLocked();
    });
    const before = [...calls];
    await act(async () => {
      old.retry();
      old.mark(['a'], true);
      old.markAllRead();
    });
    await settle();
    expect(calls).toEqual(before);
  });

  test('a hint cancellation continuation cannot refetch a new session with the same client', async () => {
    const client = createQueryClient();
    mount(client);
    await waitFor(() => expect(count()).toBe(2));
    const cancel = client.cancelQueries.bind(client);
    let release!: () => void;
    const held = new Promise<void>((resolve) => {
      release = resolve;
    });
    let hold = true;
    let cancellations = 0;
    client.cancelQueries = async (...args) => {
      const wait = hold;
      cancellations++;
      await cancel(...args);
      if (wait) await held;
    };
    await act(async () => {
      await emit(INBOX_CHANGED, null);
    });
    expect(cancellations).toBe(1);
    await act(async () => {
      sessionLocked();
      dropUnlockedData(client);
    });
    cleanup();
    hold = false;
    mount(client);
    await waitFor(() => expect(count()).toBe(2));
    const before = lists();
    await act(async () => {
      release();
    });
    await settle();
    expect(lists()).toBe(before);
  });

  test('late listener registrations unlisten after lock without starting a read', async () => {
    const registrations: (() => void)[] = [];
    const unlistened: string[] = [];
    mockIPC((cmd, args) => {
      calls.push(cmd);
      if (cmd === 'plugin:event|listen') {
        const input = args as { handler: number };
        return new Promise<number>((resolve) => {
          registrations.push(() => resolve(input.handler));
        });
      }
      if (cmd === 'plugin:event|unlisten') {
        unlistened.push((args as { event: string }).event);
      }
      return null;
    });
    mount();
    expect(registrations).toHaveLength(2);
    await act(async () => {
      sessionLocked();
    });
    await act(async () => {
      for (const registered of registrations) registered();
    });
    await waitFor(() => expect(unlistened).toHaveLength(2));
    expect(unlistened.sort()).toEqual(['inbox-changed', 'pulse-changed']);
    expect(lists()).toBe(0);
    expect(calls).not.toContain('notifier_info');
  });
});
