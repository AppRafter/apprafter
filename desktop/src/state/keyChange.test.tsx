// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Security page's view of a key change: the 5 s poll on bun's fake clock, and which
// operation the key buttons wait for.
import { afterEach, beforeEach, describe, expect, jest, test } from 'bun:test';
import { QueryClientProvider, useQuery } from '@tanstack/react-query';
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks';
import { act, cleanup, renderHook } from '@testing-library/react';
import type { ReactNode } from 'react';
import type { OpId } from '../ipc/generated/OpId';
import type { OpView } from '../ipc/operations';
import { appInfo } from '../test/fixtures';
import { settleIpc } from '../test/settle';
import { runningTitle, useKeyChangePoll } from './keyChange';
import { PANEL_POLL_MS } from './keyChangeText';
import { useLockInfo } from './lockInfo';
import { appInfoQuery } from './platform';
import { createQueryClient } from './queryClient';

let calls: string[];
beforeEach(() => {
  calls = [];
  mockIPC((cmd) => {
    calls.push(cmd);
    if (cmd === 'app_info') return appInfo();
    if (cmd === 'lock_info') {
      return {
        report: null,
        limits: [],
        app: {
          nonDumpable: true,
          denyAttach: null,
          coreOff: true,
          memoryLocked: true,
          processDacl: null,
        },
      };
    }
    return null;
  });
});
afterEach(async () => {
  cleanup();
  await settleIpc();
  clearMocks();
});

async function onFakeTime(body: () => Promise<void>) {
  jest.useFakeTimers();
  try {
    await body();
  } finally {
    act(() => {
      jest.runOnlyPendingTimers();
    });
    jest.useRealTimers();
  }
}

const flush = () =>
  act(async () => {
    for (let i = 0; i < 20; i += 1) await Promise.resolve();
  });
const pass = (ms: number) =>
  act(async () => {
    jest.advanceTimersByTime(ms);
    for (let i = 0; i < 20; i += 1) await Promise.resolve();
  });
const reads = (cmd: string) => calls.filter((c) => c === cmd).length;

function poll(active: boolean) {
  const client = createQueryClient();
  const wrapper = ({ children }: { children: ReactNode }) => (
    <QueryClientProvider client={client}>{children}</QueryClientProvider>
  );
  return renderHook(
    ({ on }: { on: boolean }) => {
      useQuery(appInfoQuery);
      useLockInfo();
      useKeyChangePoll(on);
    },
    { wrapper, initialProps: { on: active } },
  );
}

describe('the look at a key change that has not finished', () => {
  test('app_info and lock_info are read again every 5 s, and no sooner', async () => {
    await onFakeTime(async () => {
      poll(true);
      await flush();
      const apps = reads('app_info');
      const locks = reads('lock_info');
      await pass(PANEL_POLL_MS - 1);
      expect([reads('app_info'), reads('lock_info')]).toEqual([apps, locks]);
      await pass(1);
      expect([reads('app_info'), reads('lock_info')]).toEqual([apps + 1, locks + 1]);
      await pass(PANEL_POLL_MS);
      expect([reads('app_info'), reads('lock_info')]).toEqual([apps + 2, locks + 2]);
    });
  });

  test('anything else is not looked at again, and the look stops when the change ends or the page goes', async () => {
    await onFakeTime(async () => {
      const { rerender, unmount } = poll(false);
      await flush();
      const apps = reads('app_info');
      await pass(PANEL_POLL_MS * 3);
      expect(reads('app_info')).toBe(apps);
      rerender({ on: true });
      await pass(PANEL_POLL_MS);
      expect(reads('app_info')).toBe(apps + 1);
      rerender({ on: false });
      await pass(PANEL_POLL_MS * 2);
      expect(reads('app_info')).toBe(apps + 1);
      rerender({ on: true });
      unmount();
      await pass(PANEL_POLL_MS * 2);
      expect(reads('app_info')).toBe(apps + 1);
    });
  });
});

describe('what the key buttons wait for', () => {
  const op = (opId: OpId, state: 'running' | 'finished' | null, title = `op ${opId}`): OpView => ({
    opId,
    summary: state === null ? null : { opId, title, target: null, state, startedAtMs: 1 },
    stage: null,
    progress: null,
    lines: [],
    end: null,
    live: false,
    attachError: null,
  });

  test('the operation the key buttons wait for: the first that runs, none when none does', () => {
    expect(runningTitle(new Map())).toBeNull();
    expect(
      runningTitle(
        new Map([
          [1, op(1, 'finished')],
          [2, op(2, null)],
        ]),
      ),
    ).toBeNull();
    expect(
      runningTitle(
        new Map([
          [1, op(1, 'finished')],
          [3, op(3, 'running', 'Renew the token of prod')],
        ]),
      ),
    ).toBe('Renew the token of prod');
  });
});
