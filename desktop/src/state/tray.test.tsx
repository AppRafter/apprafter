// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The tray's shared truth (WI-952) at the state layer, over the real typed API and the Tauri
// mock IPC boundary: the owner's read waits for the one listener registration that stays and
// answers once after it; a later registration — a remount's — reads again; a passive consumer
// starts no fetch and follows the owner's entry; and the Settings rows' capability projection
// says exactly what the read said — unknown while nothing answered, the refusal's own safe
// words after a failure, never a guess, never "unsupported" for unchecked. The coalescing of
// the hints and the reply retirement live with the owner (shell/TrayHost.tsx) and are proven
// in the actual App (shell/App.trayNotice.test.tsx).
import { afterEach, beforeEach, describe, expect, test } from 'bun:test';
import { QueryClientProvider, useQuery, useQueryClient } from '@tanstack/react-query';
import { emit } from '@tauri-apps/api/event';
import { clearMocks, mockIPC, mockWindows } from '@tauri-apps/api/mocks';
import { act, cleanup, render, screen } from '@testing-library/react';
import { IpcError } from '../ipc/api';
import { TRAY_CHANGED } from '../ipc/generated/events';
import type { TrayCapability } from '../ipc/generated/TrayCapability';
import type { TrayInfo } from '../ipc/generated/TrayInfo';
import type { UiError } from '../ipc/generated/UiError';
import { settleIpc, until } from '../test/settle';
import { createQueryClient } from './queryClient';
import {
  readTrayInfoAfterListener,
  TRAY_KEY,
  trayCapabilityOf,
  trayListenerLanded,
  useTrayInfo,
} from './tray';

let answer: TrayInfo | { refuse: UiError };
let reads = 0;

beforeEach(() => {
  answer = { capability: { status: 'available' }, closeNotice: null };
  reads = 0;
  mockWindows('main');
  mockIPC(
    (cmd) => {
      if (cmd !== 'tray_info') return null;
      reads += 1;
      if ('refuse' in answer) return Promise.reject(answer.refuse);
      return structuredClone(answer);
    },
    { shouldMockEvents: true },
  );
});

afterEach(async () => {
  cleanup();
  await settleIpc();
  clearMocks();
});

const refusalError = (message: string): UiError =>
  ({
    code: 'apprafter::tray::io',
    message,
    help: null,
    causes: [],
    fields: {},
  }) as UiError;

const theTray = (capability: TrayCapability, closeNotice: TrayInfo['closeNotice'] = null) => ({
  capability,
  closeNotice,
});

/** The owner's observer, exactly as shell/TrayHost.tsx mounts it. */
function OwnerProbe() {
  const client = useQueryClient();
  const query = useQuery({
    queryKey: TRAY_KEY,
    queryFn: () => readTrayInfoAfterListener(client),
    staleTime: Infinity,
  });
  return <div>{query.isPending ? 'pending' : query.isError ? 'error' : 'answered'}</div>;
}

/** A passive consumer, exactly as the Settings dialog mounts it. */
function PassiveProbe() {
  const read = useTrayInfo();
  return (
    <div>
      {read.isPending ? 'pending' : read.isError ? `error: ${read.error?.message}` : 'answered'}
    </div>
  );
}

describe('the tray read (state/tray)', () => {
  test('the owner read waits for the first registration, answers once after it, and a later registration reads again', async () => {
    const client = createQueryClient();
    render(
      <QueryClientProvider client={client}>
        <OwnerProbe />
      </QueryClientProvider>,
    );
    expect(screen.getByText('pending')).toBeDefined();
    await act(settleIpc);
    // Nothing is read before the listener is in place.
    expect(reads).toBe(0);
    // The registration that stays releases the read.
    await act(async () => {
      trayListenerLanded(client);
      await settleIpc();
    });
    await until('the read ran once', () => reads === 1);
    expect(screen.getByText('answered')).toBeDefined();
    // A remount's registration (the first stays registered) reads again, so what changed
    // while nothing listened is heard of no other way.
    await act(async () => {
      answer = theTray({ status: 'unavailable', reason: 'The status area reports no tray' });
      trayListenerLanded(client);
      await settleIpc();
    });
    await until('the re-read ran', () => reads === 2);
  });

  test('a passive consumer fetches nothing and follows the owner’s entry', async () => {
    const client = createQueryClient();
    render(
      <QueryClientProvider client={client}>
        <OwnerProbe />
        <PassiveProbe />
      </QueryClientProvider>,
    );
    expect(screen.getAllByText('pending')).toHaveLength(2);
    await act(settleIpc);
    // Neither side read before the listener's registration.
    expect(reads).toBe(0);
    // The owner's registration releases its one read; the passive leaf follows the entry.
    await act(async () => {
      trayListenerLanded(client);
      await settleIpc();
    });
    await until('the passive consumer heard the entry', () => reads === 1);
    expect(screen.getAllByText('answered')).toHaveLength(2);
    // No second read for the second consumer: the leaf started no fetch of its own.
    await act(settleIpc);
    expect(reads).toBe(1);
  });

  test('the registration precedes the read: what the cache says then is what answers', async () => {
    const client = createQueryClient();
    render(
      <QueryClientProvider client={client}>
        <OwnerProbe />
      </QueryClientProvider>,
    );
    await act(async () => {
      await emit(TRAY_CHANGED, null);
      await settleIpc();
    });
    // A hint before any registration changes nothing by itself — and is answered anyway: the
    // read the registration releases answers the cache as it stands then.
    await act(async () => {
      answer = theTray({ status: 'available' }, { requestId: 3 });
      trayListenerLanded(client);
      await settleIpc();
    });
    await until('the read answered the current cache', () => reads === 1);
    expect(client.getQueryData<TrayInfo>(TRAY_KEY)?.closeNotice).toEqual({ requestId: 3 });
  });

  test('a refused read is the entry’s error, not an answer', async () => {
    const client = createQueryClient();
    answer = { refuse: refusalError('the tray write failed') };
    render(
      <QueryClientProvider client={client}>
        <OwnerProbe />
        <PassiveProbe />
      </QueryClientProvider>,
    );
    await act(async () => {
      trayListenerLanded(client);
      await settleIpc();
    });
    await until(
      'the error landed',
      () => screen.queryByText('error: the tray write failed') !== null,
    );
    expect(reads).toBe(1);
  });
});

describe('the Settings rows’ capability projection', () => {
  const READ = (data: TrayInfo | undefined, error: Error | null = null, isPending = false) => ({
    data,
    error,
    isPending: isPending && data === undefined && error === null,
    isError: error !== null,
  });

  test('the generated answer is shown as it is, null reason included', () => {
    expect(trayCapabilityOf(READ(theTray({ status: 'available' })))).toEqual({
      status: 'available',
    });
    expect(trayCapabilityOf(READ(theTray({ status: 'unknown', reason: null })))).toEqual({
      status: 'unknown',
    });
    expect(
      trayCapabilityOf(READ(theTray({ status: 'unknown', reason: 'Not measured yet.' }))),
    ).toEqual({ status: 'unknown', reason: 'Not measured yet.' });
    expect(
      trayCapabilityOf(
        READ(theTray({ status: 'unavailable', reason: 'The status area reports no tray' })),
      ),
    ).toEqual({ status: 'unavailable', reason: 'The status area reports no tray' });
    expect(
      trayCapabilityOf(
        READ(theTray({ status: 'unsupported', reason: 'No system tray is provided' })),
      ),
    ).toEqual({ status: 'unsupported', reason: 'No system tray is provided' });
  });

  test('no answer yet is unknown ("not been checked"), a failure is unknown with its own safe words', () => {
    expect(trayCapabilityOf(READ(undefined, null, true))).toEqual({ status: 'unknown' });
    expect(trayCapabilityOf(READ(undefined))).toEqual({ status: 'unknown' });
    expect(
      trayCapabilityOf(
        READ(undefined, new IpcError('tray_info', refusalError('the tray read failed'))),
      ),
    ).toEqual({ status: 'unknown', reason: 'the tray read failed' });
    expect(trayCapabilityOf(READ(undefined, new Error('something else')))).toEqual({
      status: 'unknown',
      reason: 'something else',
    });
  });
});
