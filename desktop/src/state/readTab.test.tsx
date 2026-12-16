// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The state owner (state/readTab.ts) against the generated H1 fixture pack only: the reads'
// answers are the pack's own genuine LiveRead objects (fresh clones, never rebuilt or
// overridden), the transport is a local spy over the frozen D5Api signatures, and ONE global
// ReadId allocator is shared by every kind and both targets, as the app's own would be. The
// owner is mounted as the shell hosts a tab — the tab host's scope, its Activity hide/show,
// its TabContext — over a real QueryClient, with the lock applied exactly as LockGate applies
// it. A scope that ends while the owner stays mounted (the lock's own order) uses the same
// Scope and TabContext directly. The clock is fake and moved by the test where a cadence is
// exercised (GOTCHA-332: the count is the intervals', never elapsed wall time); no sleep, no
// browser, no wire.
import { expect, jest, test } from 'bun:test';
import { focusManager, type QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { act, cleanup, render } from '@testing-library/react';
import { type ReactNode, useLayoutEffect } from 'react';
import { uiErrorOf } from '../ipc/api';
import { H1_SCREEN_FIXTURES } from '../ipc/generated/fixtures/h1-screens';
import type { LiveRead } from '../ipc/generated/LiveRead';
import type { PlatformReport } from '../ipc/generated/PlatformReport';
import type { ReadId } from '../ipc/generated/ReadId';
import type { StatusReport } from '../ipc/generated/StatusReport';
import type { TopRead } from '../ipc/generated/TopRead';
import { newScope, type Scope, sessionLocked, sessionScope } from '../ipc/lifecycle';
import { type TabHost, tabHost } from '../test/tab';
import { dropUnlockedData } from './lock';
import { createQueryClient } from './queryClient';
import {
  type D5ReadTabApi,
  type D5ReadTabOptions,
  type D5ReadTabResult,
  useD5ReadTab,
} from './readTab';
import { ScopeContext } from './scope';
import { TabContext } from './tab';

const pack = H1_SCREEN_FIXTURES;
const TARGET = pack.target;
const OTHER = 'staging-warm';

type StatusId = keyof typeof pack.status;
type TopId = keyof typeof pack.top;
type PlatformId = keyof typeof pack.platform;

/** A closed-key lookup: an id outside the pack's own map fails to compile, never invents. */
function statusReadOf(id: StatusId): LiveRead<StatusReport> {
  const read = pack.status[id];
  if (read === undefined) throw new Error(`${id} is a status catalog id`);
  return read;
}
function topReadOf(id: TopId): LiveRead<TopRead> {
  const read = pack.top[id];
  if (read === undefined) throw new Error(`${id} is a top catalog id`);
  return read;
}
function platformReadOf(id: PlatformId): LiveRead<PlatformReport> {
  const read = pack.platform[id];
  if (read === undefined) throw new Error(`${id} is a platform catalog id`);
  return read;
}

/** Fresh clones of the genuine generated answers; the pack's own objects are never handed out. */
const statusFixture = (id: StatusId): LiveRead<StatusReport> => structuredClone(statusReadOf(id));
const topFixture = (id: TopId): LiveRead<TopRead> => structuredClone(topReadOf(id));
const platformFixture = (id: PlatformId): LiveRead<PlatformReport> =>
  structuredClone(platformReadOf(id));

type Kind = 'status' | 'top' | 'platform';
interface ReadRecord {
  readonly kind: Kind;
  readonly target: string;
  readonly id: ReadId;
}

interface Spy {
  readonly api: D5ReadTabApi;
  readonly reads: ReadRecord[];
  readonly cancels: ReadId[];
  readonly cancelErrors: unknown[];
  readonly answers: {
    status: () => Promise<LiveRead<StatusReport>>;
    top: () => Promise<LiveRead<TopRead>>;
    platform: () => Promise<LiveRead<PlatformReport>>;
  };
}

/** The ONE test allocator, shared by every kind and every target, as the app's own must be. */
const allocatedIds: ReadId[] = [];
let lastId: ReadId = 0;
const nextReadId = (): ReadId => {
  lastId += 1;
  allocatedIds.push(lastId);
  return lastId;
};

/** A local transport mock: the frozen method signatures, every ask recorded, no wire anywhere. */
function spyApi(overrides: Partial<Spy['answers']> = {}): Spy {
  const reads: ReadRecord[] = [];
  const cancels: ReadId[] = [];
  const cancelErrors: unknown[] = [];
  const answers: Spy['answers'] = {
    status: () => Promise.resolve(statusFixture('status-healthy')),
    top: () => Promise.resolve(topFixture('top-measured-with-other')),
    platform: () => Promise.resolve(platformFixture('platform-stack')),
    ...overrides,
  };
  const api: D5ReadTabApi = {
    clusterStatus: (target, id) => {
      reads.push({ kind: 'status', target, id });
      return answers.status();
    },
    clusterTop: (target, id) => {
      reads.push({ kind: 'top', target, id });
      return answers.top();
    },
    platformShow: (target, id) => {
      reads.push({ kind: 'platform', target, id });
      return answers.platform();
    },
    readCancel: (id) => {
      cancels.push(id);
      return Promise.resolve();
    },
  };
  return { api, reads, cancels, cancelErrors, answers };
}

interface Sink {
  current: D5ReadTabResult | null;
}
interface OptionsHolder {
  current: D5ReadTabOptions;
}

/** Records each committed owner result; the test asserts on the latest. */
function Probe({ options, holder }: { options: OptionsHolder; holder: Sink }): null {
  const result = useD5ReadTab(options.current);
  useLayoutEffect(() => {
    holder.current = result;
  });
  return null;
}

function sinkOptions(
  spy: Spy,
  overrides: Partial<D5ReadTabOptions>,
): {
  options: OptionsHolder;
  holder: Sink;
} {
  const holder: Sink = { current: null };
  const options: OptionsHolder = {
    current: {
      target: TARGET,
      section: 'overview',
      api: spy.api,
      nextReadId,
      onCancelError: (reason: unknown) => spy.cancelErrors.push(reason),
      errorOf: uiErrorOf,
      refresh: '15',
      live: true,
      visibility: { visible: true, minimized: null },
      pauseHidden: true,
      ...overrides,
    },
  };
  return { options, holder };
}

interface Mounted {
  readonly client: QueryClient;
  readonly tab: TabHost;
  readonly spy: Spy;
  readonly holder: Sink;
  rerender(change?: Partial<D5ReadTabOptions>): void;
  unmount(): void;
}

/** The owner as a future frame mounts it: inside the tab host's scope and TabContext. */
function mountOwner({
  overrides = {},
  client = createQueryClient(),
  spy = spyApi(),
}: {
  overrides?: Partial<D5ReadTabOptions>;
  client?: QueryClient;
  spy?: Spy;
} = {}): Mounted {
  const { options, holder } = sinkOptions(spy, overrides);
  const tab = tabHost(TARGET);
  const tree = (): ReactNode => (
    <QueryClientProvider client={client}>
      <tab.Tab>
        <Probe options={options} holder={holder} />
      </tab.Tab>
    </QueryClientProvider>
  );
  const { rerender, unmount } = render(tree());
  return {
    client,
    tab,
    spy,
    holder,
    rerender: (change: Partial<D5ReadTabOptions> = {}) => {
      options.current = { ...options.current, ...change };
      rerender(tree());
    },
    unmount,
  };
}

interface MountedBare {
  readonly client: QueryClient;
  readonly spy: Spy;
  readonly holder: Sink;
  readonly scope: Scope;
  endScope(): void;
  unmount(): void;
}

/** The owner on a scope the test ends while it stays mounted — the lock's own order. */
function mountBareOwner({
  overrides = {},
  client = createQueryClient(),
  spy = spyApi(),
}: {
  overrides?: Partial<D5ReadTabOptions>;
  client?: QueryClient;
  spy?: Spy;
} = {}): MountedBare {
  const { options, holder } = sinkOptions(spy, overrides);
  const handle = newScope(sessionScope());
  const tree = (): ReactNode => (
    <QueryClientProvider client={client}>
      <ScopeContext value={handle.scope}>
        <TabContext
          value={{ tab: { key: 'tab-bare', target: TARGET, section: 'target' }, active: true }}
        >
          <Probe options={options} holder={holder} />
        </TabContext>
      </ScopeContext>
    </QueryClientProvider>
  );
  const { unmount } = render(tree());
  return { client, spy, holder, scope: handle.scope, endScope: () => handle.end(), unmount };
}

/** The owner's committed result; a null there is a bug in the test, not a pass. */
function currentOf(holder: Sink): D5ReadTabResult {
  const current = holder.current;
  if (current === null) throw new Error('the owner has not rendered yet');
  return current;
}

const countKind = (mounted: { spy: Spy }, kind: Kind): number =>
  mounted.spy.reads.filter((read) => read.kind === kind).length;
const countTarget = (mounted: { spy: Spy }, target: string): number =>
  mounted.spy.reads.filter((read) => read.target === target).length;
const pendingStatusId = (mounted: { spy: Spy }): ReadId => {
  const id = mounted.spy.reads.filter((read) => read.kind === 'status').at(-1)?.id;
  if (id === undefined) throw new Error('a pending status read had started');
  return id;
};

/** Microtask turns and one macrotask beat (the query notifications are timer-scheduled). */
const flush = async (): Promise<void> => {
  await act(async () => {
    await new Promise<void>((resolve) => {
      setTimeout(resolve, 0);
    });
    for (let i = 0; i < 20; i += 1) await Promise.resolve();
  });
};

/**
 * The same beat on the fake clock: what was asked settles on microtasks, the notification
 * timers then run, and nothing else moves — the interval clock stays where it was.
 */
const beat = async (): Promise<void> => {
  await act(async () => {
    for (let i = 0; i < 20; i += 1) await Promise.resolve();
    jest.advanceTimersByTime(0);
    for (let i = 0; i < 20; i += 1) await Promise.resolve();
    jest.advanceTimersByTime(0);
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

/** A read the test settles itself, with `late` where the answer must not replace what is held. */
function heldStatus(late: LiveRead<StatusReport> = statusFixture('status-upgrade-available')): {
  read: () => Promise<LiveRead<StatusReport>>;
  release: () => void;
} {
  let release!: (value: LiveRead<StatusReport>) => void;
  const read = (): Promise<LiveRead<StatusReport>> =>
    new Promise((resolve) => {
      release = resolve;
    });
  return { read, release: () => release(late) };
}

const idsAreUnique = (): void => {
  expect(new Set(allocatedIds).size).toBe(allocatedIds.length);
};

test('initial Overview starts exactly the status and the shared Top, and no platform read', async () => {
  const mounted = mountOwner();
  await flush();
  expect(countKind(mounted, 'status')).toBe(1);
  expect(countKind(mounted, 'top')).toBe(1);
  expect(countKind(mounted, 'platform')).toBe(0);
  expect(mounted.spy.reads.every((read) => read.target === TARGET)).toBe(true);
  const owner = currentOf(mounted.holder);
  expect(owner.statusRead.status).toBe('ready');
  expect(owner.topRead.status).toBe('ready');
  expect(owner.platformRead.status).toBe('pending');
  // cachedStatus is the very object the status view carries — the same query entry.
  if (owner.statusRead.status !== 'ready') throw new Error('unreachable');
  expect(owner.cachedStatus).toBe(owner.statusRead.value);
  const taken = mounted.spy.reads.map((read) => read.id);
  expect(new Set(taken).size).toBe(taken.length);
  idsAreUnique();
});

test('Overview→Nodes→Overview cycles: one shared Top, no extra Top request, the status resumes', async () => {
  jest.useFakeTimers();
  try {
    const mounted = mountOwner();
    await beat();
    const topAtStart = countKind(mounted, 'top');
    const statusAtStart = countKind(mounted, 'status');
    mounted.rerender({ section: 'nodes' });
    await beat();
    // No interval has run and nothing was invalidated: the Top is one query, no new read,
    // and the status is paused, not restarted.
    expect(countKind(mounted, 'top')).toBe(topAtStart);
    expect(countKind(mounted, 'status')).toBe(statusAtStart);
    mounted.rerender({ section: 'overview' });
    await beat();
    // The Top stayed enabled across the cycle — one query, no refetch from the page change.
    expect(countKind(mounted, 'top')).toBe(topAtStart);
    // The status re-enabled with its old entry stale: the primary resumes with one fresh read.
    expect(countKind(mounted, 'status')).toBe(statusAtStart + 1);
    const owner = currentOf(mounted.holder);
    expect(owner.topRead.status).toBe('ready');
    expect(owner.statusRead.status).toBe('ready');
    idsAreUnique();
  } finally {
    cleanup();
    jest.runOnlyPendingTimers();
    jest.useRealTimers();
  }
});

test('initial Nodes starts the Top only; the status is pending with no cached status', async () => {
  const mounted = mountOwner({ overrides: { section: 'nodes' } });
  await flush();
  expect(countKind(mounted, 'top')).toBe(1);
  expect(countKind(mounted, 'status')).toBe(0);
  expect(countKind(mounted, 'platform')).toBe(0);
  const owner = currentOf(mounted.holder);
  expect(owner.topRead.status).toBe('ready');
  expect(owner.statusRead.status).toBe('pending');
  expect(owner.cachedStatus).toBeNull();
});

test('on Nodes the cached status is the same object from the Overview read, no new status request', async () => {
  const mounted = mountOwner();
  await flush();
  const owner = currentOf(mounted.holder);
  if (owner.cachedStatus === null) throw new Error('the Overview read had landed');
  const cached = owner.cachedStatus;
  mounted.rerender({ section: 'nodes' });
  await flush();
  const onNodes = currentOf(mounted.holder);
  // The same ['live', target, 'status'] entry, the same object, its own `at` untouched.
  expect(onNodes.cachedStatus).toBe(cached);
  expect(onNodes.cachedStatus?.at).toBe(cached.at);
  expect(countKind(mounted, 'status')).toBe(1);
  expect(mounted.client.getQueryData<LiveRead<StatusReport>>(['live', TARGET, 'status'])).toBe(
    cached,
  );
});

test('primaryReadAt is Overview’s own status read’s reached at — never the pending secondary Top’s', async () => {
  let releaseTop!: (value: LiveRead<TopRead>) => void;
  const topGate = new Promise<LiveRead<TopRead>>((resolve) => {
    releaseTop = resolve;
  });
  const mounted = mountOwner({ spy: spyApi({ top: () => topGate }) });
  await flush();
  const owner = currentOf(mounted.holder);
  expect(owner.topRead.status).toBe('pending');
  expect(owner.statusRead.status).toBe('ready');
  if (owner.statusRead.status !== 'ready') throw new Error('unreachable');
  // The instant is the status read's own `at`, shown while the secondary never answered.
  expect(owner.primaryReadAt).toBe(owner.statusRead.value.at);
  expect(owner.primaryFetching).toBe(false);
  releaseTop(topFixture('top-measured-with-other'));
  await flush();
  const after = currentOf(mounted.holder);
  if (after.statusRead.status !== 'ready' || after.topRead.status !== 'ready') {
    throw new Error('unreachable');
  }
  expect(after.primaryReadAt).toBe(after.statusRead.value.at);
});

test('primaryReadAt follows the shown section: Nodes’ top and Platform’s platform', async () => {
  const mounted = mountOwner({ overrides: { section: 'nodes' } });
  await flush();
  expect(countKind(mounted, 'status')).toBe(0);
  const onNodes = currentOf(mounted.holder);
  if (onNodes.topRead.status !== 'ready') throw new Error('unreachable');
  expect(onNodes.primaryReadAt).toBe(onNodes.topRead.value.at);
  expect(onNodes.statusRead.status).toBe('pending');
  mounted.rerender({ section: 'platform' });
  await flush();
  const onPlatform = currentOf(mounted.holder);
  if (onPlatform.platformRead.status !== 'ready') throw new Error('unreachable');
  expect(onPlatform.primaryReadAt).toBe(onPlatform.platformRead.value.at);
  // Back on Overview the header fact is the STATUS read's own again: each section's primary
  // keeps its own last success under this owner — the platform read did not overwrite it.
  mounted.rerender({ section: 'overview' });
  await flush();
  const backOnOverview = currentOf(mounted.holder);
  if (backOnOverview.statusRead.status !== 'ready') throw new Error('unreachable');
  expect(backOnOverview.primaryReadAt).toBe(backOnOverview.statusRead.value.at);
});

test('the instant is kept per section, retained across a failed read, and never crosses a target', async () => {
  const mounted = mountOwner();
  await flush();
  const first = currentOf(mounted.holder);
  if (first.statusRead.status !== 'ready') throw new Error('unreachable');
  const at = first.statusRead.value.at;
  // A section whose primary never read shows no instant — the status read does not leak.
  mounted.rerender({ section: 'platform' });
  expect(currentOf(mounted.holder).primaryReadAt).toBeNull();
  await flush();
  // Back on Overview the instant is the status read's again.
  mounted.rerender({ section: 'overview' });
  expect(currentOf(mounted.holder).primaryReadAt).toBe(at);
  // A refused read is never a success: the retained instant stays, honestly older.
  mounted.spy.answers.status = () => Promise.reject(pack.fence);
  currentOf(mounted.holder).refresh();
  await flush();
  const failed = currentOf(mounted.holder);
  expect(failed.statusRead.status).toBe('error');
  expect(failed.primaryReadAt).toBe(at);
  // A new target starts from nothing: the old target's instant must not show through.
  mounted.spy.answers.status = () => Promise.resolve(statusFixture('status-healthy'));
  mounted.rerender({ target: OTHER });
  expect(currentOf(mounted.holder).primaryReadAt).toBeNull();
  await flush();
  const renewed = currentOf(mounted.holder);
  if (renewed.statusRead.status !== 'ready') throw new Error('unreachable');
  expect(renewed.primaryReadAt).toBe(renewed.statusRead.value.at);
});

test('a non-reached read is never a last success, whatever it answered', async () => {
  const mounted = mountOwner({
    spy: spyApi({ status: () => Promise.resolve(statusFixture('status-ctor-failed')) }),
  });
  await flush();
  const unreached = currentOf(mounted.holder);
  if (unreached.statusRead.status !== 'ready') throw new Error('unreachable');
  expect(unreached.statusRead.value.reach.status).not.toBe('reached');
  expect(unreached.primaryReadAt).toBeNull();
});

test('primaryFetching marks exactly the shown section’s in-flight primary read', async () => {
  const held = heldStatus();
  const mounted = mountOwner({ spy: spyApi({ status: held.read }) });
  await flush();
  const waiting = currentOf(mounted.holder);
  expect(waiting.statusRead.status).toBe('pending');
  expect(waiting.primaryFetching).toBe(true);
  held.release();
  await flush();
  const landed = currentOf(mounted.holder);
  expect(landed.statusRead.status).toBe('ready');
  expect(landed.primaryFetching).toBe(false);
});

test('Platform reads platform only — no extra Top and no status', async () => {
  const mounted = mountOwner({ overrides: { section: 'platform' } });
  await flush();
  expect(countKind(mounted, 'platform')).toBe(1);
  expect(countKind(mounted, 'top')).toBe(0);
  expect(countKind(mounted, 'status')).toBe(0);
  const owner = currentOf(mounted.holder);
  expect(owner.platformRead.status).toBe('ready');
  expect(owner.topRead.status).toBe('pending');
  expect(owner.statusRead.status).toBe('pending');
  expect(owner.cachedStatus).toBeNull();
});

test('the gates start no auto read; a hidden tab pauses the cadence and its refresh; focus is no refetch', async () => {
  jest.useFakeTimers();
  try {
    const mounted = mountOwner();
    await beat();
    const start = allocatedIds.length;
    // A hidden window pauses whatever the switches say.
    mounted.rerender({ visibility: { visible: false, minimized: true } });
    await tick(15_000);
    expect(allocatedIds.length).toBe(start);
    // Shown again, the re-enabled reads ask at once, and the cadence runs on.
    mounted.rerender({ visibility: { visible: true, minimized: null } });
    await beat();
    expect(allocatedIds.length).toBe(start + 2);
    await tick(15_000);
    expect(allocatedIds.length).toBe(start + 4);
    // The minimized pause is the saved switch: minimized with the pause on polls nothing.
    mounted.rerender({ visibility: { visible: true, minimized: true } });
    await tick(60_000);
    expect(allocatedIds.length).toBe(start + 4);
    // A null minimized is an unknown, never a pause claim — but the saved switch decides:
    // with the pause off, a minimized window polls (the re-enabled ask, then the cadence).
    mounted.rerender({ pauseHidden: false });
    await beat();
    expect(allocatedIds.length).toBe(start + 6);
    await tick(15_000);
    expect(allocatedIds.length).toBe(start + 8);
    // An inactive tab polls nothing, its manual refresh does no work, and the window focus
    // is no refetch; shown again, the tab reads again.
    mounted.rerender({ visibility: { visible: true, minimized: null }, pauseHidden: true });
    await act(async () => {
      mounted.tab.hide();
      focusManager.setFocused(false);
      for (let i = 0; i < 20; i += 1) await Promise.resolve();
      focusManager.setFocused(true);
      for (let i = 0; i < 20; i += 1) await Promise.resolve();
    });
    currentOf(mounted.holder).refresh();
    await beat();
    expect(allocatedIds.length).toBe(start + 8);
    await tick(60_000);
    expect(allocatedIds.length).toBe(start + 8);
    mounted.tab.show();
    await beat();
    expect(allocatedIds.length).toBe(start + 10);
    idsAreUnique();
  } finally {
    cleanup();
    focusManager.setFocused(undefined);
    jest.runOnlyPendingTimers();
    jest.useRealTimers();
  }
});

test('explicit refresh starts exactly the shown section’s kinds — with the live switch off too', async () => {
  const mounted = mountOwner();
  await flush();
  mounted.holder.current?.refresh();
  await flush();
  // Overview: status + the shared Top; platform stays silent.
  expect(countKind(mounted, 'status')).toBe(2);
  expect(countKind(mounted, 'top')).toBe(2);
  expect(countKind(mounted, 'platform')).toBe(0);
  mounted.rerender({ section: 'nodes' });
  mounted.holder.current?.refresh();
  await flush();
  // Nodes: the Top only — and no fresh status poll rides along.
  expect(countKind(mounted, 'status')).toBe(2);
  expect(countKind(mounted, 'top')).toBe(3);
  expect(countKind(mounted, 'platform')).toBe(0);
  mounted.rerender({ section: 'platform' });
  await flush();
  // Platform: its own read (the re-enabled first ask, then the refresh's own — the refresh
  // of a still-running first read would be TanStack's dedupe, not a second ask).
  expect(countKind(mounted, 'platform')).toBe(1);
  mounted.holder.current?.refresh();
  await flush();
  expect(countKind(mounted, 'platform')).toBe(2);
  expect(countKind(mounted, 'top')).toBe(3);
  // With the live switch off, the manual refresh still works — the gate it honours is the
  // tab/window/scope one, not the switch. (Re-enabling adds nothing: the masks stay off.)
  mounted.rerender({ section: 'overview', live: false });
  mounted.holder.current?.refresh();
  await flush();
  expect(countKind(mounted, 'status')).toBe(3);
  expect(countKind(mounted, 'top')).toBe(4);
  expect(countKind(mounted, 'platform')).toBe(2);
  idsAreUnique();
});

test('a manual refresh honours the latest window gates', async () => {
  const mounted = mountOwner();
  await flush();
  const reads = (): number => countTarget(mounted, TARGET);
  // A hidden window: no work.
  mounted.rerender({ visibility: { visible: false, minimized: true } });
  mounted.holder.current?.refresh();
  await flush();
  expect(reads()).toBe(2);
  // Minimized with the saved pause on: no work.
  mounted.rerender({ visibility: { visible: true, minimized: true } });
  mounted.holder.current?.refresh();
  await flush();
  expect(reads()).toBe(2);
  // The same pause off: the refresh works (its re-enabled ask, then the refresh's own).
  mounted.rerender({ pauseHidden: false });
  await flush();
  expect(reads()).toBe(4);
  mounted.holder.current?.refresh();
  await flush();
  expect(reads()).toBe(6);
  // A null minimized is no pause: the refresh works even with the saved pause on (the gate
  // was already open, so the page change itself starts nothing).
  mounted.rerender({ visibility: { visible: true, minimized: null }, pauseHidden: true });
  mounted.holder.current?.refresh();
  await flush();
  expect(reads()).toBe(8);
  mounted.holder.current?.refresh();
  await flush();
  expect(reads()).toBe(10);
  idsAreUnique();
});

test('a hidden tab’s retained refresh does no work until the tab is shown again', async () => {
  const mounted = mountOwner();
  await flush();
  const reads = (): number => countTarget(mounted, TARGET);
  const retained = currentOf(mounted.holder).refresh;
  mounted.tab.hide();
  await flush();
  retained();
  mounted.holder.current?.refresh();
  await flush();
  expect(reads()).toBe(2);
  mounted.tab.show();
  await flush();
  // The shown tab reads again (its stale entry refetches on resubscribing).
  expect(reads()).toBeGreaterThan(2);
  retained();
  await flush();
  expect(reads()).toBeGreaterThan(4);
  idsAreUnique();
});

test('a handler kept from the old target starts nothing after the target changed', async () => {
  const mounted = mountOwner();
  await flush();
  const retired = currentOf(mounted.holder).refresh;
  mounted.rerender({ target: OTHER });
  await flush();
  // The new target's own first reads have started.
  const onOther = countTarget(mounted, OTHER);
  expect(onOther).toBe(2);
  expect(countTarget(mounted, TARGET)).toBe(2);
  // The retired handler: no cross-request for either target.
  retired();
  await flush();
  expect(countTarget(mounted, OTHER)).toBe(onOther);
  expect(countTarget(mounted, TARGET)).toBe(2);
  // The current handler works for the target it was made for.
  currentOf(mounted.holder).refresh();
  await flush();
  expect(countTarget(mounted, OTHER)).toBe(onOther + 2);
  expect(countTarget(mounted, TARGET)).toBe(2);
  idsAreUnique();
});

test('a pending read is cancelled once on hide; its late answer is ignored; the previous data stays', async () => {
  jest.useFakeTimers();
  try {
    const mounted = mountOwner();
    await beat();
    const first = mounted.client.getQueryData<LiveRead<StatusReport>>(['live', TARGET, 'status']);
    if (first === undefined) throw new Error('the first status read had landed');
    const held = heldStatus();
    mounted.spy.answers.status = held.read;
    await tick(15_000);
    const id = pendingStatusId(mounted);
    mounted.tab.hide();
    await beat();
    expect(mounted.spy.cancels).toEqual([id]);
    expect(mounted.spy.cancelErrors).toEqual([]);
    held.release();
    await beat();
    // The cancelled read's late answer — a different fixture — does not replace what is held.
    expect(mounted.client.getQueryData<LiveRead<StatusReport>>(['live', TARGET, 'status'])).toBe(
      first,
    );
    expect(mounted.spy.cancels).toEqual([id]);
  } finally {
    cleanup();
    jest.runOnlyPendingTimers();
    jest.useRealTimers();
  }
});

test('a scope that ends while the owner stays mounted closes it; a retained refresh does no work', async () => {
  jest.useFakeTimers();
  try {
    const bare = mountBareOwner();
    await beat();
    const first = bare.client.getQueryData<LiveRead<StatusReport>>(['live', TARGET, 'status']);
    if (first === undefined) throw new Error('the first status read had landed');
    const held = heldStatus();
    bare.spy.answers.status = held.read;
    await tick(15_000);
    const id = pendingStatusId(bare);
    const retained = currentOf(bare.holder).refresh;
    act(() => {
      bare.endScope();
    });
    await beat();
    const closed = currentOf(bare.holder);
    expect(closed.closed).toBe(true);
    expect(closed.statusRead.status).toBe('pending');
    expect(closed.topRead.status).toBe('pending');
    expect(closed.platformRead.status).toBe('pending');
    expect(closed.cachedStatus).toBeNull();
    expect(closed.polling).toBe(false);
    // The closed owner answers no freshness either: no retained instant, no fetch claim.
    expect(closed.primaryReadAt).toBeNull();
    expect(closed.primaryFetching).toBe(false);
    expect(bare.spy.cancels).toEqual([id]);
    // The in-flight read's late answer lands in nothing, no later poll starts, and neither
    // the retained handler nor the closed owner's current one does any work.
    held.release();
    await beat();
    // The foundation's interval stops at its own next beat: the closed render re-resolves
    // the foundation's `enabled`, and the beat that fires before the clock moves clears the
    // timer. One beat of a kind that was polling at the end is the foundation's own
    // semantics, not work this owner started; from there the clock is frozen.
    await tick(60_000);
    const afterSettled = allocatedIds.length;
    await tick(60_000);
    await tick(60_000);
    expect(allocatedIds.length).toBe(afterSettled);
    retained();
    closed.refresh();
    await beat();
    expect(allocatedIds.length).toBe(afterSettled);
    expect(bare.client.getQueryData<LiveRead<StatusReport>>(['live', TARGET, 'status'])).toBe(
      first,
    );
    expect(bare.spy.cancelErrors).toEqual([]);
  } finally {
    cleanup();
    jest.runOnlyPendingTimers();
    jest.useRealTimers();
  }
});

test('a closed tab leaves nothing behind: its pending read is cancelled and its retained handler is inert', async () => {
  jest.useFakeTimers();
  try {
    const mounted = mountOwner();
    await beat();
    const first = mounted.client.getQueryData<LiveRead<StatusReport>>(['live', TARGET, 'status']);
    if (first === undefined) throw new Error('the first status read had landed');
    const held = heldStatus();
    mounted.spy.answers.status = held.read;
    await tick(15_000);
    const id = pendingStatusId(mounted);
    const retained = currentOf(mounted.holder).refresh;
    const whenOpen = allocatedIds.length;
    mounted.tab.close();
    await beat();
    expect(mounted.spy.cancels).toEqual([id]);
    retained();
    mounted.holder.current?.refresh();
    await beat();
    held.release();
    await beat();
    await tick(60_000);
    await tick(60_000);
    expect(allocatedIds.length).toBe(whenOpen);
    expect(mounted.client.getQueryData<LiveRead<StatusReport>>(['live', TARGET, 'status'])).toBe(
      first,
    );
    expect(mounted.spy.cancelErrors).toEqual([]);
  } finally {
    cleanup();
    jest.runOnlyPendingTimers();
    jest.useRealTimers();
  }
});

test('the lock boundary closes the owner and empties the cache; a new unlocked owner reads fresh data', async () => {
  const client = createQueryClient();
  const mounted = mountOwner({ client });
  await flush();
  const idsBeforeLock = allocatedIds.length;
  act(() => {
    sessionLocked();
    dropUnlockedData(client);
  });
  await flush();
  expect(mounted.tab.scope.gone()).toBe(true);
  const locked = currentOf(mounted.holder);
  expect(locked.closed).toBe(true);
  expect(locked.statusRead.status).toBe('pending');
  expect(locked.cachedStatus).toBeNull();
  expect(locked.polling).toBe(false);
  expect(client.getQueryData<LiveRead<StatusReport>>(['live', TARGET, 'status'])).toBeUndefined();
  expect(client.getQueryData<LiveRead<TopRead>>(['live', TARGET, 'top'])).toBeUndefined();
  // The closed owner's refresh starts nothing; the ids stay where the lock left them.
  locked.refresh();
  await flush();
  expect(allocatedIds.length).toBe(idsBeforeLock);
  expect(countTarget(mounted, TARGET)).toBe(2);
  // A new owner in the new unlocked session, on the same client, reads fresh data. The
  // replacement owner for the same target name inherits nothing: until its OWN read lands
  // there is no instant, not the previous owner's.
  const fresh = mountOwner({ client });
  expect(currentOf(fresh.holder).primaryReadAt).toBeNull();
  await flush();
  const renewed = currentOf(fresh.holder);
  expect(renewed.closed).toBe(false);
  expect(renewed.statusRead.status).toBe('ready');
  if (renewed.statusRead.status !== 'ready') throw new Error('unreachable');
  expect(renewed.primaryReadAt).toBe(renewed.statusRead.value.at);
  expect(renewed.cachedStatus).not.toBeNull();
  expect(
    client.getQueryData<LiveRead<StatusReport>>(['live', TARGET, 'status']),
  ).not.toBeUndefined();
  expect(countTarget(fresh, TARGET)).toBe(2);
  idsAreUnique();
  fresh.unmount();
});

test('two owners on one query client stay isolated per target with unique ids', async () => {
  const client = createQueryClient();
  const home = mountOwner({ client });
  const away = mountOwner({ overrides: { target: OTHER }, client });
  await flush();
  expect(countTarget(home, TARGET)).toBe(2);
  expect(countTarget(home, OTHER)).toBe(0);
  expect(countTarget(away, OTHER)).toBe(2);
  expect(countTarget(away, TARGET)).toBe(0);
  const homeStatus = client.getQueryData<LiveRead<StatusReport>>(['live', TARGET, 'status']);
  const awayStatus = client.getQueryData<LiveRead<StatusReport>>(['live', OTHER, 'status']);
  if (homeStatus === undefined || awayStatus === undefined) {
    throw new Error('both status reads had landed');
  }
  // Same genuine fixture content, two distinct cache entries — never one shared object.
  expect(homeStatus.at).toBe(awayStatus.at);
  expect(homeStatus).not.toBe(awayStatus);
  idsAreUnique();
  home.unmount();
  away.unmount();
});

test('a primary rejection maps through errorOf even with an old cache entry; a secondary keeps the genuine reach', async () => {
  jest.useFakeTimers();
  try {
    const mounted = mountOwner();
    await beat();
    const first = mounted.client.getQueryData<LiveRead<StatusReport>>(['live', TARGET, 'status']);
    if (first === undefined) throw new Error('the first status read had landed');
    // The next status read refuses with the pack's own genuine UiError sample.
    mounted.spy.answers.status = () => Promise.reject(pack.fence);
    await tick(15_000);
    await beat();
    const failed = currentOf(mounted.holder);
    // The error is the primary's truth even though the old entry still sits in the cache.
    expect(failed.statusRead.status).toBe('error');
    if (failed.statusRead.status !== 'error') throw new Error('unreachable');
    expect(failed.statusRead.error).toBe(pack.fence);
    expect(mounted.client.getQueryData<LiveRead<StatusReport>>(['live', TARGET, 'status'])).toBe(
      first,
    );
    // The secondary's genuine union is carried unchanged: the store refusal stays a reach.
    mounted.spy.answers.top = () => Promise.resolve(topFixture('top-store-refused'));
    mounted.rerender({ section: 'nodes' });
    mounted.holder.current?.refresh();
    await beat();
    const refused = currentOf(mounted.holder);
    if (refused.topRead.status !== 'ready') throw new Error('unreachable');
    expect(refused.topRead.value.reach.status).toBe('store_refused');
    expect(refused.statusRead.status).toBe('error');
    expect(mounted.spy.cancelErrors).toEqual([]);
  } finally {
    cleanup();
    jest.runOnlyPendingTimers();
    jest.useRealTimers();
  }
});
