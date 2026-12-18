// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The per-target notification switch's state (WI-819) over the real typed
// API and the mock IPC seam: the leaf reads ONLY the Shell-owned notifier
// entry (one read, the owner's), the write waits for the native ack and
// then the read-back with no optimistic flip, a read-back that does not
// show the saved value says so while the producer's answer stands, a
// refused write toasts and asks for no read-back, re-entry is disabled,
// and a leaf whose tab closed or whose session ended retires its write —
// nothing touches the shared key or the next unlock. Deterministic by held
// promises, never by the clock (GOTCHA-332).
import { afterEach, beforeEach, describe, expect, test } from 'bun:test';
import { QueryClientProvider } from '@tanstack/react-query';
import { emit } from '@tauri-apps/api/event';
import { clearMocks, mockIPC, mockWindows } from '@tauri-apps/api/mocks';
import { act, cleanup, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { ToastProvider, ToastViewport } from '../components/Toast';
import { PULSE_CHANGED } from '../ipc/generated/events';
import type { NotifierInfo } from '../ipc/generated/NotifierInfo';
import { resetLifecycle, sessionLocked } from '../ipc/lifecycle';
import { settleIpc } from '../test/settle';
import { useShellInbox } from './inbox';
import { dropUnlockedData } from './lock';
import { type TargetNotificationsState, useTargetNotifications } from './notifier';
import { createQueryClient } from './queryClient';

const REFUSAL = {
  code: 'apprafter::desktop::store_refused',
  message: 'the store refused this ask',
  help: null,
  causes: [],
  fields: {},
};

let info: NotifierInfo;
let calls: string[];
let failInfo: boolean;
let failSet: boolean;
let holdSet = false;
let releaseSet: (() => void) | null = null;
let holdInfo = false;
let releaseInfo: (() => void) | null = null;
/** What a held notifier_info answers when released; absent, its own snapshot. */
let holdPayload: NotifierInfo | null = null;
let setArgs: { target: string; enabled: boolean }[];

beforeEach(() => {
  resetLifecycle();
  holdPayload = null;
  info = {
    state: { status: 'running' },
    targets: [
      {
        target: 'prod',
        health: 'unknown',
        approvals: null,
        approvalsUnknownReason: null,
        reach: null,
        platformVersion: null,
        checkedAt: null,
        lastContact: null,
        nextCheck: null,
        enabled: true,
      },
    ],
  };
  calls = [];
  failInfo = false;
  failSet = false;
  holdSet = false;
  releaseSet = null;
  holdInfo = false;
  releaseInfo = null;
  setArgs = [];
  mockWindows('main');
  mockIPC(
    (cmd, args) => {
      calls.push(cmd);
      if (cmd === 'notifier_info') {
        if (failInfo) return Promise.reject({ ...REFUSAL });
        if (holdInfo) {
          return new Promise<NotifierInfo>((resolve) => {
            const snapshot = structuredClone(info);
            releaseInfo = () => resolve(holdPayload ?? snapshot);
          });
        }
        return structuredClone(info);
      }
      if (cmd === 'notifier_set_target') {
        const { target, enabled } = (args ?? {}) as { target?: string; enabled?: boolean };
        setArgs.push({ target: String(target), enabled: Boolean(enabled) });
        if (failSet) return Promise.reject({ ...REFUSAL });
        if (holdSet) {
          return new Promise<null>((resolve) => {
            releaseSet = () => {
              info = {
                ...structuredClone(info),
                targets: structuredClone(info.targets).map((row) =>
                  row.target === target ? { ...row, enabled: Boolean(enabled) } : row,
                ),
              };
              resolve(null);
            };
          });
        }
        info = {
          ...structuredClone(info),
          targets: structuredClone(info.targets).map((row) =>
            row.target === target ? { ...row, enabled: Boolean(enabled) } : row,
          ),
        };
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

let owner: ReturnType<typeof useShellInbox> | undefined;
let leaf: TargetNotificationsState | undefined;

function Probe() {
  owner = useShellInbox();
  leaf = useTargetNotifications();
  const current = leaf;
  return (
    <div>
      <span data-busy={String(current.busy)} />
      <button type="button" onClick={() => current.setEnabled('prod', false)}>
        turn prod off
      </button>
      <button type="button" onClick={() => current.retry()}>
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

const pulse = () => leaf?.state.data?.targets.find((row) => row.target === 'prod');
const reads = () => calls.filter((cmd) => cmd === 'notifier_info').length;
const settle = () => act(() => new Promise((resolve) => setTimeout(resolve, 0)));

describe('useTargetNotifications', () => {
  test('the leaf reads the Shell-owned entry only, and a hint refreshes it once', async () => {
    mount();
    await waitFor(() => expect(owner?.notifier.isSuccess).toBe(true));
    await settle();
    expect(reads()).toBe(1); // the leaf never fetched beside the owner
    expect(pulse()?.enabled).toBe(true);
    await act(async () => {
      await emit(PULSE_CHANGED, null);
    });
    await waitFor(() => expect(reads()).toBe(2)); // the hint is the owner's one refresh
    expect(pulse()?.enabled).toBe(true);
  });

  test('the write waits for the ack and then the read-back, with no optimistic flip', async () => {
    const user = mount();
    await waitFor(() => expect(pulse()?.enabled).toBe(true));
    holdSet = true;
    holdInfo = true;
    await user.click(screen.getByRole('button', { name: 'turn prod off' }));
    expect(leaf?.busy).toBe(true);
    expect(pulse()?.enabled).toBe(true); // the producer value stands while the ack flies
    await act(async () => {
      releaseSet?.();
    });
    expect(setArgs).toEqual([{ target: 'prod', enabled: false }]);
    await waitFor(() => expect(releaseInfo).not.toBeNull()); // the read-back was asked
    expect(leaf?.busy).toBe(true);
    expect(pulse()?.enabled).toBe(true);
    await act(async () => {
      releaseInfo?.();
    });
    await waitFor(() => expect(pulse()?.enabled).toBe(false));
    await waitFor(() => expect(leaf?.busy).toBe(false));
    const ackAt = calls.indexOf('notifier_set_target');
    expect(calls.indexOf('notifier_info', ackAt)).toBeGreaterThan(ackAt);
  });

  test('a read-back that does not show the saved value says so; the stale answer never flips', async () => {
    const user = mount();
    await waitFor(() => expect(pulse()?.enabled).toBe(true));
    holdPayload = structuredClone(info);
    holdInfo = true;
    await user.click(screen.getByRole('button', { name: 'turn prod off' }));
    // The ack answered, but the read-back's answer is the stale producer state.
    const current = leaf;
    if (!current) throw new Error('the leaf must exist');
    await waitFor(() => expect(releaseInfo).not.toBeNull());
    expect(pulse()?.enabled).toBe(true);
    await act(async () => {
      releaseInfo?.();
    });
    expect(await screen.findByText(/did not confirm/)).toBeDefined();
    await waitFor(() => expect(leaf?.busy).toBe(false));
    expect(pulse()?.enabled).toBe(true); // the stale answer never restored or flipped
  });

  test('a refused write toasts, keeps the producer state and asks for no read-back', async () => {
    const user = mount();
    await waitFor(() => expect(pulse()?.enabled).toBe(true));
    failSet = true;
    await user.click(screen.getByRole('button', { name: 'turn prod off' }));
    expect(await screen.findByText('the store refused this ask')).toBeDefined();
    await settle();
    expect(pulse()?.enabled).toBe(true);
    expect(leaf?.busy).toBe(false);
    expect(reads()).toBe(1); // no read-back for a refused write
    expect(setArgs).toEqual([{ target: 'prod', enabled: false }]);
  });

  test('re-entry is disabled while a write is in flight', async () => {
    const user = mount();
    await waitFor(() => expect(pulse()?.enabled).toBe(true));
    holdSet = true;
    await user.click(screen.getByRole('button', { name: 'turn prod off' }));
    await user.click(screen.getByRole('button', { name: 'turn prod off' }));
    await settle();
    expect(setArgs).toHaveLength(1);
    await act(async () => {
      releaseSet?.();
    });
    await waitFor(() => expect(leaf?.busy).toBe(false));
  });

  test('a leaf whose tab closed retires its write: no read-back, no toast, no busy leak', async () => {
    const user = mount();
    await waitFor(() => expect(pulse()?.enabled).toBe(true));
    holdSet = true;
    await user.click(screen.getByRole('button', { name: 'turn prod off' }));
    cleanup();
    const before = reads();
    await act(async () => {
      releaseSet?.();
    });
    await settle();
    expect(reads()).toBe(before); // the retired leaf asks for no read-back
    expect(screen.queryByText(/did not confirm/)).toBeNull();
    expect(screen.queryByText('the store refused this ask')).toBeNull();
  });

  test('a session that has ended retires hints, writes and retries into no next unlock', async () => {
    mount();
    await waitFor(() => expect(pulse()?.enabled).toBe(true));
    const stale = leaf;
    if (!stale) throw new Error('the leaf must exist');
    sessionLocked();
    const before = [...calls];
    await act(async () => {
      await emit(PULSE_CHANGED, null);
      stale.setEnabled('prod', false);
      stale.retry();
    });
    await settle();
    expect(calls).toEqual(before);
    expect(setArgs).toHaveLength(0);
  });

  test('a client carried across the lock cannot be queried by a retired write', async () => {
    const client = createQueryClient();
    const user = mount(client);
    await waitFor(() => expect(pulse()?.enabled).toBe(true));
    holdSet = true;
    await user.click(screen.getByRole('button', { name: 'turn prod off' }));
    const cancel = client.cancelQueries.bind(client);
    let release!: () => void;
    const held = new Promise<void>((resolve) => {
      release = resolve;
    });
    client.cancelQueries = async (...args) => {
      await cancel(...args);
      await held;
    };
    await act(async () => {
      releaseSet?.();
    });
    const before = reads();
    await act(async () => {
      sessionLocked();
      dropUnlockedData(client);
    });
    cleanup();
    await act(async () => {
      release();
    });
    await settle();
    expect(reads()).toBe(before);
    mount(client);
    await waitFor(() => expect(owner?.notifier.isSuccess).toBe(true));
    expect(setArgs).toEqual([{ target: 'prod', enabled: false }]);
  });
});
