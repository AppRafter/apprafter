// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The D.5 live foundation at its own boundary, with no IPC in it at all: the injected host is
// plain JavaScript — a literal read-id counter, reads the test settles itself, a cancel it can
// refuse — so the wrapper, the policy and the hook are driven directly. The clock is fake and
// moved by the test (GOTCHA-332: the count is the intervals', never elapsed wall time), the
// data is the generated fixtures', and the lock of the last test is the existing boundary
// applied the way LockGate applies it. Nothing of the Shell, the screens or the wire is here.
import { expect, jest, test } from 'bun:test';
import { focusManager, QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, cleanup, render, renderHook } from '@testing-library/react';
import type { ReactNode } from 'react';
import type { LiveRead } from '../ipc/generated/LiveRead';
import type { ReadId } from '../ipc/generated/ReadId';
import type { StatusReport } from '../ipc/generated/StatusReport';
import { newScope, type Scope, sessionLocked, sessionScope } from '../ipc/lifecycle';
import { statusFixture } from '../ipc/mock/d5-fixtures';
import { tabHost } from '../test/tab';
import {
  type D5LiveReadOptions,
  isLivePolling,
  type LivePollingGate,
  type LiveReadHost,
  readWithAbort,
  refreshMs,
  useD5LiveRead,
} from './live';
import { dropUnlockedData } from './lock';
import { createQueryClient } from './queryClient';
import { ScopeContext } from './scope';
import { TabContext } from './tab';

type Options = D5LiveReadOptions<StatusReport> & { readonly tabActive: boolean };

const TARGET = 'prod-eu';
const KEY = ['live', TARGET, 'status'] as const;

const healthy = (): LiveRead<StatusReport> => statusFixture('status-healthy');

interface HostSpy {
  readonly host: LiveReadHost<StatusReport>;
  readonly ids: ReadId[];
  readonly reads: { target: string; id: ReadId }[];
  readonly cancels: ReadId[];
  readonly cancelErrors: unknown[];
}

/** A host of plain spies: ids from a literal counter, every ask recorded, no wire anywhere. */
function spyHost(
  read: (target: string, id: ReadId) => Promise<LiveRead<StatusReport>>,
  readCancel: (id: ReadId) => Promise<void> = () => Promise.resolve(),
): HostSpy {
  let next: ReadId = 0;
  const ids: ReadId[] = [];
  const reads: { target: string; id: ReadId }[] = [];
  const cancels: ReadId[] = [];
  const cancelErrors: unknown[] = [];
  return {
    ids,
    reads,
    cancels,
    cancelErrors,
    host: {
      nextReadId: () => {
        next += 1;
        ids.push(next);
        return next;
      },
      read: (target, id) => {
        reads.push({ target, id });
        return read(target, id);
      },
      readCancel: (id) => {
        cancels.push(id);
        return readCancel(id);
      },
      onCancelError: (reason) => {
        cancelErrors.push(reason);
      },
    },
  };
}

/** A host whose reads come off a queue the test fills; a read past the queue is a failure. */
function queuedHost(
  queue: ((target: string, id: ReadId) => Promise<LiveRead<StatusReport>>)[],
  why: string,
): HostSpy {
  return spyHost((target, id) => {
    const next = queue.shift();
    if (next === undefined) throw new Error(why);
    return next(target, id);
  });
}

/**
 * A read the test settles itself: it starts when asked and ends when released — with `late`
 * where the answer it brings must differ from the data the owner already holds.
 */
function heldRead(late: LiveRead<StatusReport> = healthy()): {
  read: (target: string, id: ReadId) => Promise<LiveRead<StatusReport>>;
  release: () => void;
} {
  let release!: (value: LiveRead<StatusReport>) => void;
  const read = () =>
    new Promise<LiveRead<StatusReport>>((resolve) => {
      release = resolve;
    });
  return { read, release: () => release(late) };
}

/** Microtask turns, so what was asked has landed: never a wait on the clock. */
const settle = async (): Promise<void> => {
  for (let i = 0; i < 20; i += 1) await Promise.resolve();
};

const flush = async (): Promise<void> => {
  await act(async () => {
    for (let i = 0; i < 20; i += 1) await Promise.resolve();
  });
};

/** One stretch of the cadence, moved on the fake clock, with what it brought. */
const tick = async (ms: number): Promise<void> => {
  await act(async () => {
    jest.advanceTimersByTime(ms);
    for (let i = 0; i < 20; i += 1) await Promise.resolve();
  });
};

function mountLive(
  host: LiveReadHost<StatusReport>,
  overrides: Partial<Options> = {},
  client: QueryClient = createQueryClient(),
  scope: Scope = sessionScope(),
) {
  const holder: { current: Options } = {
    current: {
      target: TARGET,
      kind: 'status',
      host,
      refresh: '15',
      live: true,
      visibility: { visible: true, minimized: null },
      pauseHidden: true,
      tabActive: true,
      ...overrides,
    },
  };
  const { result, rerender, unmount } = renderHook(
    () => useD5LiveRead<StatusReport>(holder.current),
    {
      wrapper: ({ children }: { children: ReactNode }) => (
        <QueryClientProvider client={client}>
          <ScopeContext value={scope}>
            <TabContext
              value={{
                tab: { key: 'tab-1', target: holder.current.target, section: 'overview' },
                active: holder.current.tabActive,
              }}
            >
              {children}
            </TabContext>
          </ScopeContext>
        </QueryClientProvider>
      ),
    },
  );
  return {
    client,
    result,
    unmount,
    rerender: (change: Partial<Options>) => {
      holder.current = { ...holder.current, ...change };
      rerender();
    },
  };
}

/** The one owner a tab mounts: the hook with its injected settings and visibility, no more. */
function Probe({ spy }: { spy: HostSpy }): null {
  useD5LiveRead<StatusReport>({
    target: TARGET,
    kind: 'status',
    host: spy.host,
    refresh: '15',
    live: true,
    visibility: { visible: true, minimized: null },
    pauseHidden: true,
  });
  return null;
}

test('refreshMs maps every saved refresh to its exact millisecond cadence', () => {
  expect(refreshMs('5')).toBe(5_000);
  expect(refreshMs('15')).toBe(15_000);
  expect(refreshMs('30')).toBe(30_000);
  expect(refreshMs('60')).toBe(60_000);
});

test('the polling truth table: tab, live, window visible and the minimized pause decide together', () => {
  const on = {
    tabActive: true,
    live: true,
    visibility: { visible: true, minimized: false },
    pauseHidden: true,
  } satisfies LivePollingGate;
  expect(isLivePolling(on)).toBe(true);
  // A hidden window pauses whatever the switches say: the tray lives there.
  expect(isLivePolling({ ...on, visibility: { visible: false, minimized: false } })).toBe(false);
  expect(isLivePolling({ ...on, visibility: { visible: false, minimized: true } })).toBe(false);
  expect(isLivePolling({ ...on, visibility: { visible: false, minimized: null } })).toBe(false);
  // The minimized pause is the saved switch; an unknown (null) is no pause, never a claim.
  expect(isLivePolling({ ...on, visibility: { visible: true, minimized: true } })).toBe(false);
  expect(isLivePolling({ ...on, visibility: { visible: true, minimized: null } })).toBe(true);
  expect(
    isLivePolling({ ...on, pauseHidden: false, visibility: { visible: true, minimized: true } }),
  ).toBe(true);
  expect(
    isLivePolling({ ...on, pauseHidden: false, visibility: { visible: false, minimized: true } }),
  ).toBe(false);
  expect(isLivePolling({ ...on, live: false })).toBe(false);
  expect(isLivePolling({ ...on, tabActive: false })).toBe(false);
});

test('an already-aborted signal starts no read and allocates no id', async () => {
  const spy = spyHost(() => Promise.resolve(healthy()));
  const controller = new AbortController();
  controller.abort();
  let caught: unknown;
  await readWithAbort(spy.host, TARGET, controller.signal).catch((reason: unknown) => {
    caught = reason;
  });
  expect(caught).toBe(controller.signal.reason);
  expect(spy.ids).toEqual([]);
  expect(spy.reads).toEqual([]);
});

test('an abort in flight cancels its one id for the target as given, the listener in place first', async () => {
  // The wrapper listens before it asks: a read that aborts inside itself is heard, and its
  // answer — it may still settle — passes through exactly as the read gave it.
  const inside = new AbortController();
  const syncSpy = spyHost(() => {
    inside.abort();
    inside.abort();
    return Promise.resolve(healthy());
  });
  const syncRead = readWithAbort(syncSpy.host, TARGET, inside.signal);
  await settle();
  expect(syncSpy.ids).toEqual([1]);
  expect(syncSpy.reads).toEqual([{ target: TARGET, id: 1 }]);
  expect(syncSpy.cancels).toEqual([1]);
  expect(syncSpy.cancelErrors).toEqual([]);
  expect(await syncRead).toEqual(healthy());

  // The read already waited on: one abort, one cancel — a second abort is none.
  const controller = new AbortController();
  const held = heldRead();
  const spy = spyHost(held.read);
  const read = readWithAbort(spy.host, TARGET, controller.signal);
  await settle();
  expect(spy.reads).toEqual([{ target: TARGET, id: 1 }]);
  controller.abort();
  controller.abort();
  await settle();
  expect(spy.cancels).toEqual([1]);
  held.release();
  expect(await read).toEqual(healthy());
  expect(spy.cancels).toEqual([1]);
});

test('a settled read is detached: aborting afterwards cancels nothing', async () => {
  const controller = new AbortController();
  const spy = spyHost(() => Promise.resolve(healthy()));
  expect(await readWithAbort(spy.host, TARGET, controller.signal)).toEqual(healthy());
  controller.abort();
  await settle();
  expect(spy.cancels).toEqual([]);
  expect(spy.cancelErrors).toEqual([]);
});

test('a refused readCancel hands its reason to onCancelError, unmodified', async () => {
  const refusal = new Error('synthetic cancel refusal');
  const controller = new AbortController();
  const held = heldRead();
  const spy = spyHost(held.read, () => Promise.reject(refusal));
  const read = readWithAbort(spy.host, TARGET, controller.signal);
  await settle();
  controller.abort();
  await settle();
  expect(spy.cancels).toEqual([1]);
  expect(spy.cancelErrors).toEqual([refusal]);
  expect(spy.cancelErrors[0]).toBe(refusal);
  held.release();
  await read;
});

test('a hidden tab cancels its in-flight read by id and keeps the last data', async () => {
  jest.useFakeTimers();
  try {
    const first = healthy();
    const held = heldRead(statusFixture('status-upgrade-available'));
    const spy = queuedHost(
      [() => Promise.resolve(first), held.read],
      'no poll was expected after the tab hid',
    );
    const mounted = mountLive(spy.host);
    await flush();
    expect(mounted.client.getQueryData<LiveRead<StatusReport>>(KEY)).toEqual(first);
    await tick(15_000);
    expect(spy.ids).toEqual([1, 2]);
    mounted.rerender({ tabActive: false });
    await flush();
    expect(spy.cancels).toEqual([2]);
    expect(spy.cancelErrors).toEqual([]);
    // The last data stays cached while the tab is hidden.
    expect(mounted.client.getQueryData<LiveRead<StatusReport>>(KEY)).toEqual(first);
    held.release();
    await flush();
    // The cancelled read's late answer — a different read, status-upgrade-available — does not
    // replace the healthy one the tab already held.
    expect(mounted.client.getQueryData<LiveRead<StatusReport>>(KEY)).toEqual(first);
  } finally {
    cleanup();
    jest.runOnlyPendingTimers();
    jest.useRealTimers();
  }
});

test('a real Activity hide runs the cleanup that cancels, and the scope is still alive', async () => {
  const tab = tabHost(TARGET);
  const held = heldRead();
  const spy = spyHost(held.read);
  render(
    <QueryClientProvider client={createQueryClient()}>
      <tab.Tab>
        <Probe spy={spy} />
      </tab.Tab>
    </QueryClientProvider>,
  );
  await flush();
  expect(spy.reads).toEqual([{ target: TARGET, id: 1 }]);
  tab.hide();
  await flush();
  expect(spy.cancels).toEqual([1]);
  expect(spy.cancelErrors).toEqual([]);
  expect(tab.scope.gone()).toBe(false);
  held.release();
});

test('an unmount cancels the owned read', async () => {
  const held = heldRead();
  const spy = spyHost(held.read);
  const mounted = mountLive(spy.host);
  await flush();
  expect(spy.reads).toEqual([{ target: TARGET, id: 1 }]);
  mounted.unmount();
  await flush();
  expect(spy.cancels).toEqual([1]);
  expect(spy.cancelErrors).toEqual([]);
  held.release();
});

test('a scope that ends cancels the read, starts no later one and ignores a late answer', async () => {
  jest.useFakeTimers();
  try {
    const first = healthy();
    const held = heldRead(statusFixture('status-upgrade-available'));
    const spy = queuedHost(
      [() => Promise.resolve(first), held.read],
      'no read was expected after the scope ended',
    );
    const own = newScope(sessionScope());
    const mounted = mountLive(spy.host, {}, createQueryClient(), own.scope);
    await flush();
    expect(mounted.client.getQueryData<LiveRead<StatusReport>>(KEY)).toEqual(first);
    await tick(15_000);
    expect(spy.ids).toEqual([1, 2]);
    act(() => {
      own.end();
    });
    await flush();
    expect(spy.cancels).toEqual([2]);
    await tick(60_000);
    await tick(60_000);
    expect(spy.ids).toEqual([1, 2]);
    held.release();
    await flush();
    // The late answer — a different read, status-upgrade-available — is not what the ended
    // scope's owner leaves behind: the healthy read taken before it stands.
    expect(mounted.client.getQueryData<LiveRead<StatusReport>>(KEY)).toEqual(first);
  } finally {
    cleanup();
    jest.runOnlyPendingTimers();
    jest.useRealTimers();
  }
});

test('a window pause or a live toggle stops later polls and keeps the waiter', async () => {
  jest.useFakeTimers();
  try {
    const first = healthy();
    const tray = heldRead();
    const live = heldRead();
    const spy = queuedHost(
      [() => Promise.resolve(first), tray.read, live.read],
      'no poll was expected while paused',
    );
    const mounted = mountLive(spy.host);
    await flush();
    expect(mounted.client.getQueryData<LiveRead<StatusReport>>(KEY)).toEqual(first);
    await tick(15_000);
    expect(spy.ids).toEqual([1, 2]);
    // To the tray: the waiter runs on — no cancel — and no poll follows it.
    mounted.rerender({ visibility: { visible: false, minimized: true } });
    await flush();
    expect(spy.cancels).toEqual([]);
    await tick(60_000);
    expect(spy.ids).toEqual([1, 2]);
    tray.release();
    await flush();
    expect(mounted.client.getQueryData<LiveRead<StatusReport>>(KEY)).toEqual(healthy());
    // Shown again, the owner asks again; the live switch off mid-wait pauses, never cancels.
    mounted.rerender({ visibility: { visible: true, minimized: false } });
    await flush();
    expect(spy.ids).toEqual([1, 2, 3]);
    mounted.rerender({ live: false });
    await flush();
    expect(spy.cancels).toEqual([]);
    await tick(60_000);
    expect(spy.ids).toEqual([1, 2, 3]);
    live.release();
    await flush();
    expect(mounted.client.getQueryData<LiveRead<StatusReport>>(KEY)).toEqual(healthy());
  } finally {
    cleanup();
    jest.runOnlyPendingTimers();
    jest.useRealTimers();
  }
});

test('the cadence follows the refresh setting and a window focus never refetches', async () => {
  jest.useFakeTimers();
  try {
    // A client without the defaults, so the query's own refetchOnWindowFocus false is the one
    // that answers.
    const spy = spyHost(() => Promise.resolve(healthy()));
    const mounted = mountLive(spy.host, {}, new QueryClient());
    await flush();
    expect(spy.ids).toEqual([1]);
    await tick(5_000);
    expect(spy.ids).toEqual([1]);
    await tick(10_000);
    expect(spy.ids).toEqual([1, 2]);
    // The saved cadence changes to five seconds: the next poll follows it.
    mounted.rerender({ refresh: '5' });
    await tick(5_000);
    expect(spy.ids).toEqual([1, 2, 3]);
    // The window focus is not a refresh: live data follows its own interval alone. TanStack
    // hears its focus manager — never a synthetic window event, which nothing here listens
    // for — so the query is blurred, then focused again, and its own refetchOnWindowFocus
    // false is what answers.
    await act(async () => {
      focusManager.setFocused(false);
      for (let i = 0; i < 20; i += 1) await Promise.resolve();
      focusManager.setFocused(true);
      for (let i = 0; i < 20; i += 1) await Promise.resolve();
    });
    await tick(1_000);
    expect(spy.ids).toEqual([1, 2, 3]);
  } finally {
    cleanup();
    focusManager.setFocused(undefined);
    jest.runOnlyPendingTimers();
    jest.useRealTimers();
  }
});

test('an inactive tab starts no reads across intervals', async () => {
  jest.useFakeTimers();
  try {
    const spy = spyHost(() => Promise.resolve(healthy()));
    const mounted = mountLive(spy.host, { tabActive: false });
    await flush();
    await tick(60_000);
    await tick(60_000);
    expect(spy.ids).toEqual([]);
    expect(spy.reads).toEqual([]);
    expect(mounted.result.current.data).toBeUndefined();
    expect(mounted.result.current.fetchStatus).toBe('idle');
  } finally {
    cleanup();
    jest.runOnlyPendingTimers();
    jest.useRealTimers();
  }
});

test('the existing session lock drops the hidden live cache', async () => {
  const tab = tabHost(TARGET);
  const client = createQueryClient();
  const spy = spyHost(() => Promise.resolve(healthy()));
  render(
    <QueryClientProvider client={client}>
      <tab.Tab>
        <Probe spy={spy} />
      </tab.Tab>
    </QueryClientProvider>,
  );
  await flush();
  expect(client.getQueryData<LiveRead<StatusReport>>(KEY)).toEqual(healthy());
  tab.hide();
  await flush();
  // Hidden, the last data is still the tab's, and no effect of the hidden tab drops it: its
  // read had settled, so the hide's own cancel is none.
  expect(client.getQueryData<LiveRead<StatusReport>>(KEY)).toEqual(healthy());
  expect(spy.cancels).toEqual([]);
  // The lock, exactly as LockGate applies it (shell/LockGate.tsx): every unlocked query goes,
  // the hidden tab's included, and its scope ends with the session.
  act(() => {
    sessionLocked();
    dropUnlockedData(client);
  });
  await flush();
  expect(client.getQueryData<LiveRead<StatusReport>>(KEY)).toBeUndefined();
  expect(tab.scope.gone()).toBe(true);
});

// --- An identity-bearing kind (D.6 app-status, WI-1058): the identity rides the key, and an
// identity change cancels exactly the old read.

const ID_ALONE = ['web-prod', null] as const;
const ID_WEB = ['web-prod', 'web'] as const;
const KEY_ALONE = ['live', TARGET, 'app-status', 'web-prod', null] as const;
const KEY_WEB = ['live', TARGET, 'app-status', 'web-prod', 'web'] as const;

test('an app-status read keys its identity in, and an identity change cancels exactly the old read', async () => {
  jest.useFakeTimers();
  try {
    const first = healthy();
    const held = heldRead(statusFixture('status-upgrade-available'));
    const spy = queuedHost(
      [() => Promise.resolve(first), held.read, () => Promise.resolve(healthy())],
      'no read was expected for an identity nobody asked for',
    );
    const mounted = mountLive(spy.host, { kind: 'app-status', identity: ID_ALONE });
    await flush();
    // The read's answer sits under its exact identity — never under the bare kind key.
    expect(mounted.client.getQueryData<LiveRead<StatusReport>>(KEY_ALONE)).toEqual(first);
    expect(mounted.client.getQueryData<LiveRead<StatusReport>>(KEY)).toBeUndefined();
    await tick(15_000);
    expect(spy.ids).toEqual([1, 2]);
    // A changed pick (null → 'web') is a new owner: the old identity's in-flight read
    // cancels once, and nothing else is touched.
    mounted.rerender({ identity: ID_WEB });
    await flush();
    expect(spy.cancels).toEqual([2]);
    expect(spy.cancelErrors).toEqual([]);
    // The new identity reads as its own query; the old one's cached answer stays put, and
    // the cancelled read's late answer cannot replace either.
    expect(mounted.client.getQueryData<LiveRead<StatusReport>>(KEY_ALONE)).toEqual(first);
    expect(mounted.client.getQueryData<LiveRead<StatusReport>>(KEY_WEB)).toEqual(healthy());
    held.release();
    await flush();
    expect(spy.ids).toEqual([1, 2, 3]);
    expect(mounted.client.getQueryData<LiveRead<StatusReport>>(KEY_ALONE)).toEqual(first);
    expect(mounted.client.getQueryData<LiveRead<StatusReport>>(KEY_WEB)).toEqual(healthy());
  } finally {
    cleanup();
    jest.runOnlyPendingTimers();
    jest.useRealTimers();
  }
});
