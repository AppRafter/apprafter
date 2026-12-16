// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The real Shell under the real LockGate over the real typed API and the browser IPC mock
// (WI-815): the genuine Rust-produced inbox fixtures ride the mock's stateful inbox commands —
// no invented rows, no native GUI claim (this stays browserproof). What is proven here that
// the state-layer tests cannot see: the bell counting at Shell scope, the rows acting through
// the accepted panel, an entry opening/moving the target's own tab, hints reaching a hidden
// view's bell, a refused read answered with Retry, a refused write keeping the producer state,
// and the lock retiring a pending read and the next unlock reloading the IPC state.
import { afterEach, beforeEach, describe, expect, test } from 'bun:test';
import { QueryClientProvider } from '@tanstack/react-query';
import { emit } from '@tauri-apps/api/event';
import { clearMocks } from '@tauri-apps/api/mocks';
import { act, cleanup, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { ToastProvider } from '../components/Toast';
import { resetEndedAway } from '../ipc/away';
import { INBOX_CHANGED } from '../ipc/generated/events';
import type { InboxItem } from '../ipc/generated/InboxItem';
import { installMockIpc, mockD5State } from '../ipc/mock';
import { NOTIFIER_INBOX_FIXTURES } from '../ipc/mock/notifier-inbox-fixtures';
import { resetOperations } from '../ipc/operations';
import { PlatformContext } from '../state/platform';
import { createQueryClient } from '../state/queryClient';
import { appInfo } from '../test/fixtures';
import { settleIpc } from '../test/settle';
import { LockGate } from './LockGate';
import { Shell } from './Shell';

const pack = NOTIFIER_INBOX_FIXTURES;

const row = (id: string): HTMLElement => {
  const found = document.querySelector<HTMLElement>(`.inbox-row[data-id="${id}"]`);
  if (found === null) throw new Error(`no row for ${id}`);
  return found;
};

/** One more genuine entry (a clone of the pack's first row), as the mock's own append. */
function appendedEntry(): InboxItem {
  const base = pack.items[0];
  if (base === undefined) throw new Error('the fixture pack is empty');
  return { ...structuredClone(base), id: 'fixture-inbox-020', read: false };
}

const bell = (name: string | RegExp) => screen.getByRole('button', { name });

/** Wraps the mock's invoke: `around` answers (or holds) a command before the mock sees it. */
function intercept(around: (cmd: string) => Promise<unknown> | undefined): void {
  const internals = (
    window as unknown as {
      __TAURI_INTERNALS__: { invoke: (cmd: string, args?: unknown, options?: unknown) => unknown };
    }
  ).__TAURI_INTERNALS__;
  const invoke = internals.invoke;
  internals.invoke = (cmd: string, args?: unknown, options?: unknown) => {
    const held = around(cmd);
    return held !== undefined ? held : invoke(cmd, args, options);
  };
}

const uiError = (message: string): Record<string, unknown> => ({
  code: 'apprafter::desktop::store_refused',
  message,
  help: null,
  causes: [],
  fields: {},
});

describe('Shell and LockGate, the Inbox over the genuine fixtures (WI-815)', () => {
  beforeEach(() => {
    installMockIpc({ opDelayMs: 0 });
    const seeded = mockD5State().inbox;
    seeded.splice(0, seeded.length, ...structuredClone(pack.items));
  });

  afterEach(async () => {
    cleanup();
    await settleIpc();
    resetOperations();
    resetEndedAway();
    clearMocks();
  });

  /** The app starts locked; the OS route unlocks without asking anyone. */
  async function unlock() {
    render(
      <QueryClientProvider client={createQueryClient()}>
        <PlatformContext value={appInfo()}>
          <LockGate>
            <ToastProvider>
              <Shell />
            </ToastProvider>
          </LockGate>
        </PlatformContext>
      </QueryClientProvider>,
    );
    const user = userEvent.setup();
    await screen.findByRole('heading', { name: 'AppRafter is locked' });
    await user.click(screen.getByRole('button', { name: 'Unlock' }));
    return user;
  }

  async function showInbox(user: ReturnType<typeof userEvent.setup>) {
    await user.click(screen.getByRole('button', { name: /^Notifications/ }));
    await screen.findByRole('heading', { level: 1, name: 'Notifications' });
    await waitFor(() => expect(row('fixture-inbox-001')).toBeDefined());
  }

  test('the fixtures load: the bell counts ten unread over the whole list, the page shows nineteen rows', async () => {
    const user = await unlock();
    expect(await bell('Notifications, 10 unread')).toBeDefined();
    await showInbox(user);
    expect(document.querySelectorAll('.inbox-row')).toHaveLength(19);
    expect(screen.getByRole('radio', { name: 'Unread (10)' })).toBeDefined();
    // The mock's notifier runs: no banner invents a word about it.
    expect(screen.queryByText('Checking targets for new notifications')).toBeNull();
  });

  test('a row marks read and unread: the bell follows the ack and its read-back', async () => {
    const user = await unlock();
    await bell('Notifications, 10 unread');
    await showInbox(user);
    await user.click(
      within(row('fixture-inbox-001')).getByRole('button', { name: 'Mark as read' }),
    );
    await waitFor(() => {
      expect(row('fixture-inbox-001').dataset.read).toBeDefined();
      expect(bell('Notifications, 9 unread')).toBeDefined();
    });
    await user.click(
      within(row('fixture-inbox-001')).getByRole('button', { name: 'Mark as unread' }),
    );
    await waitFor(() => {
      expect(row('fixture-inbox-001').dataset.read).toBeUndefined();
      expect(bell('Notifications, 10 unread')).toBeDefined();
    });
  });

  test('mark all read: the bell confirms the zero, every row is read', async () => {
    const user = await unlock();
    await bell('Notifications, 10 unread');
    await showInbox(user);
    await user.click(screen.getByRole('button', { name: 'Mark all read' }));
    await waitFor(() => expect(bell('Notifications')).toBeDefined());
    expect(screen.getByRole('radio', { name: 'Unread (0)' })).toBeDefined();
    expect(
      Array.from(document.querySelectorAll('.inbox-row')).every((rowEl) =>
        rowEl.hasAttribute('data-read'),
      ),
    ).toBe(true);
  });

  test('the presentation filter narrows the rows and never the bell total', async () => {
    const user = await unlock();
    await bell('Notifications, 10 unread');
    await showInbox(user);
    await user.click(screen.getByRole('radio', { name: 'Unread (10)' }));
    await user.click(screen.getByRole('radio', { name: 'fixture-stage' }));
    expect(document.querySelectorAll('.inbox-row')).toHaveLength(2);
    expect(bell('Notifications, 10 unread')).toBeDefined();
    expect(screen.getByRole('radio', { name: 'Unread (10)' })).toBeDefined();
  });

  test('a hint while the Inbox is hidden refreshes the bell', async () => {
    await unlock();
    await bell('Notifications, 10 unread');
    const appended = appendedEntry();
    await act(async () => {
      mockD5State().inbox.push(appended);
      await emit(INBOX_CHANGED, null);
    });
    expect(await bell('Notifications, 11 unread')).toBeDefined();
  });

  test('a row opens the target at the producer section; a second entry moves the same tab', async () => {
    const user = await unlock();
    await showInbox(user);
    await user.click(
      within(row('fixture-inbox-001')).getByRole('button', {
        name: 'Open Approval needed on fixture-prod',
      }),
    );
    expect(screen.getByRole('tab', { name: 'fixture-prod' }).getAttribute('aria-selected')).toBe(
      'true',
    );
    expect(screen.getByRole('heading', { level: 1, name: 'Approvals' })).toBeDefined();
    // Targets view, then the second entry: the target's OWN tab moves, no second tab.
    await user.click(screen.getByRole('button', { name: /^Targets/ }));
    await showInbox(user);
    await user.click(
      within(row('fixture-inbox-019')).getByRole('button', {
        name: 'Open fixture-prod: Synced is not healthy',
      }),
    );
    expect(screen.getAllByRole('tab')).toHaveLength(1);
    expect(screen.getByRole('heading', { level: 1, name: 'Platform' })).toBeDefined();
  });

  test('a refused read is a refusal with Retry, never an empty page; Retry loads the list', async () => {
    let refused = true;
    intercept((cmd) => {
      if (refused && cmd === 'inbox_list')
        return Promise.reject(uiError('the store refused the list'));
      return undefined;
    });
    const user = await unlock();
    expect(await bell('Notifications, unread count unavailable')).toBeDefined();
    await user.click(screen.getByRole('button', { name: /^Notifications/ }));
    expect(
      await screen.findByRole('heading', { level: 2, name: 'Notifications could not be read' }),
    ).toBeDefined();
    expect(screen.getByText('the store refused the list')).toBeDefined();
    expect(document.querySelector('.inbox-row')).toBeNull();
    refused = false;
    await user.click(screen.getByRole('button', { name: 'Retry' }));
    await waitFor(() => expect(row('fixture-inbox-001')).toBeDefined());
    expect(await bell('Notifications, 10 unread')).toBeDefined();
  });

  test('a refused write toasts and keeps the producer state; the bell does not move', async () => {
    intercept((cmd) => {
      if (cmd === 'inbox_mark') return Promise.reject(uiError('the store refused the mark'));
      return undefined;
    });
    const user = await unlock();
    await bell('Notifications, 10 unread');
    await showInbox(user);
    await user.click(
      within(row('fixture-inbox-001')).getByRole('button', { name: 'Mark as read' }),
    );
    expect(await screen.findByText('the store refused the mark')).toBeDefined();
    await settleIpc();
    expect(row('fixture-inbox-001').dataset.read).toBeUndefined();
    expect(bell('Notifications, 10 unread')).toBeDefined();
  });

  test('a lock retires a pending hint read; nothing asks while locked; the next unlock reloads', async () => {
    const user = await unlock();
    await bell('Notifications, 10 unread');
    let heldAnswer: ((value: InboxItem[]) => void) | null = null;
    let askedWhileLocked = 0;
    let locked = false;
    intercept((cmd) => {
      if (cmd !== 'inbox_list') return undefined;
      if (locked) {
        askedWhileLocked += 1;
        return undefined;
      }
      return new Promise<InboxItem[]>((resolve) => {
        heldAnswer = resolve;
      });
    });
    // The hint's fresh read is held; the pending answer would say eleven.
    const appended = appendedEntry();
    await act(async () => {
      mockD5State().inbox.push(appended);
      await emit(INBOX_CHANGED, null);
    });
    await waitFor(() => expect(heldAnswer).not.toBeNull());
    await user.click(screen.getByRole('button', { name: 'Lock Ctrl+L' }));
    await screen.findByRole('heading', { name: 'AppRafter is locked' });
    locked = true;
    // The cancelled read's late answer lands into nothing; a hint then is retired unheard.
    await act(async () => {
      heldAnswer?.(structuredClone(mockD5State().inbox));
      await settleIpc();
      await emit(INBOX_CHANGED, null);
      await settleIpc();
    });
    expect(askedWhileLocked).toBe(0);
    // The producer moved on while locked; the unlock must reload, not remember.
    await act(async () => {
      for (const entry of mockD5State().inbox) entry.read = true;
    });
    await user.click(screen.getByRole('button', { name: 'Unlock' }));
    expect(await bell('Notifications')).toBeDefined();
    expect(await screen.findByRole('heading', { name: 'Open a cluster' })).toBeDefined();
    expect(screen.queryByRole('heading', { level: 1, name: 'Notifications' })).toBeNull();
  });
});
