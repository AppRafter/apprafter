// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The injected mock tab frame (WI-682) against the generated H1 fixture pack only: the reads'
// answers are the pack's own genuine LiveRead objects (fresh clones, never rebuilt), the node
// runs are the pack's own Outcome fixtures through the REAL node inspection port and host over
// the canonical operations store (the inert Tauri mock harness answers the follow), and the
// transport is a local spy over the five frozen method signatures. The owner is built by the
// explicit factory OUTSIDE React, once per test's unlocked tab scope, and the wrapper owns the
// controlled section/live/selection state as a caller would. Every wait is an event the test
// drives — a read count, a controller phase, a delivered sink call — never a timer
// (GOTCHA-332); the clock is fixed offsets from the pack's own receipt time.
import { afterEach, describe, expect, test } from 'bun:test';
import { type QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { clearMocks } from '@tauri-apps/api/mocks';
import { act, cleanup, render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { StrictMode, useState } from 'react';
import { uiErrorOf } from '../../ipc/api';
import { H1_SCREEN_FIXTURES } from '../../ipc/generated/fixtures/h1-screens';
import type { LiveRead } from '../../ipc/generated/LiveRead';
import type { OpEvent } from '../../ipc/generated/OpEvent';
import type { OpId } from '../../ipc/generated/OpId';
import type { PlatformReport } from '../../ipc/generated/PlatformReport';
import type { ReadId } from '../../ipc/generated/ReadId';
import type { StatusReport } from '../../ipc/generated/StatusReport';
import type { TopRead } from '../../ipc/generated/TopRead';
import type { WindowVisibility } from '../../ipc/generated/WindowVisibility';
import { newScope, sessionScope } from '../../ipc/lifecycle';
import { type NodeFixtureId, nodeOutcome } from '../../ipc/mock/d5-fixtures';
import { resetOperations } from '../../ipc/operations';
import { createQueryClient } from '../../state/queryClient';
import { ScopeContext } from '../../state/scope';
import { TabContext } from '../../state/tab';
import { type Harness, installHarness, uiError } from '../../test/ipc';
import { settleIpc, until } from '../../test/settle';
import { type TabHost, tabHost } from '../../test/tab';
import {
  createReadTabPreviewOwner,
  ReadTabPreview,
  type ReadTabPreviewApi,
  type ReadTabPreviewOwner,
} from './ReadTabPreview';

const pack = H1_SCREEN_FIXTURES;
const TARGET = pack.target;
const NOW = pack.at + 90_000;
const CONTACT = pack.at - 90_000;
const RECEIPT = pack.at;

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

/** One genuine node fixture outcome, narrowed at runtime; a changed pack fails, not the check. */
const completedNodeFixture = (id: NodeFixtureId) => {
  const outcome = nodeOutcome(id);
  if (outcome.status !== 'completed') throw new Error(`the generated node pack ${id} is completed`);
  return outcome;
};

/** One typed finished event over the exact genuine fixture object; no report is hand-built. */
const finishedWith = (id: NodeFixtureId): OpEvent => ({
  kind: 'finished',
  outcome: completedNodeFixture(id),
});
const cancelledEvent = (): OpEvent => ({
  kind: 'finished',
  outcome: { status: 'cancelled', cleaned: [], left: [] },
});

interface Deferred<T> {
  readonly promise: Promise<T>;
  readonly resolve: (value: T) => void;
  readonly reject: (reason: unknown) => void;
}
const deferred = <T,>(): Deferred<T> => {
  let resolve!: (value: T) => void;
  let reject!: (reason: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
};

type Kind = 'status' | 'top' | 'platform';
interface ReadRecord {
  readonly kind: Kind;
  readonly target: string;
  readonly id: ReadId;
}

/** The answers a test can set per call; each is consulted anew at every ask. */
interface SpyAnswers {
  status: () => Promise<LiveRead<StatusReport>>;
  top: () => Promise<LiveRead<TopRead>>;
  platform: () => Promise<LiveRead<PlatformReport>>;
  start: () => Promise<OpId>;
}

interface Spy {
  readonly api: ReadTabPreviewApi;
  readonly answers: SpyAnswers;
  readonly reads: ReadRecord[];
  readonly nodeStarts: string[];
  readonly cancels: ReadId[];
  readonly cancelErrors: unknown[];
}

interface SpyOptions {
  readonly status?: () => Promise<LiveRead<StatusReport>>;
  readonly top?: () => Promise<LiveRead<TopRead>>;
  readonly platform?: () => Promise<LiveRead<PlatformReport>>;
  readonly start?: () => Promise<OpId>;
  /** When set, every read_cancel refuses with exactly this reason. */
  readonly refuseCancelWith?: unknown;
}

/** A local transport mock: the frozen method signatures, every ask recorded, no wire anywhere. */
function makeSpy(over: SpyOptions = {}): Spy {
  const reads: ReadRecord[] = [];
  const nodeStarts: string[] = [];
  const cancels: ReadId[] = [];
  const cancelErrors: unknown[] = [];
  const answers: SpyAnswers = {
    status: over.status ?? (() => Promise.resolve(statusFixture('status-healthy'))),
    top: over.top ?? (() => Promise.resolve(topFixture('top-measured-with-other'))),
    platform: over.platform ?? (() => Promise.resolve(platformFixture('platform-stack'))),
    start: over.start ?? (() => Promise.reject(new Error('no node start in this test'))),
  };
  const api: ReadTabPreviewApi = {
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
      return over.refuseCancelWith !== undefined
        ? Promise.reject(over.refuseCancelWith)
        : Promise.resolve();
    },
    opStartNodeStatus: (target) => {
      nodeStarts.push(target);
      return answers.start();
    },
  };
  return { api, answers, reads, nodeStarts, cancels, cancelErrors };
}

const VISIBLE: WindowVisibility = { visible: true, minimized: null };

/** The ONE test allocator per owner, shared by every kind, as the app's own must be. */
function makeAllocator(): { nextReadId: () => ReadId } {
  let last: ReadId = 0;
  return {
    nextReadId: () => {
      last += 1;
      return last;
    },
  };
}

type Section = 'overview' | 'nodes' | 'platform';
type ScopeHandle = ReturnType<typeof newScope>;

interface Mounted {
  readonly tab: TabHost | null;
  /** Bare mode's scope handle, whose `end()` is the test's scope end (the lock's own order). */
  readonly bareScope: ScopeHandle | null;
  readonly spy: Spy;
  readonly owner: ReadTabPreviewOwner | null;
  readonly client: QueryClient;
  /** The exact status LiveRead object the wire answered, for the cache-identity check. */
  readonly servedStatus: () => LiveRead<StatusReport> | undefined;
  rerender(change?: { unlocked?: boolean; visibility?: WindowVisibility; active?: boolean }): void;
}

interface MountOptions {
  readonly section?: Section;
  readonly live?: boolean;
  readonly visibility?: WindowVisibility;
  readonly unlocked?: boolean;
  /** Build the owner with the factory (default true); false leaves the frame ownerless. */
  readonly withOwner?: boolean;
  /** Bare mode: the owner's scope through ScopeContext and an explicit TabContext, no Activity. */
  readonly bare?: boolean;
  /**
   * Bare mode only: what the frame is rendered under. `'owner'` provides the owner's scope
   * (the shell's own arrangement); `'session'` provides none, so the ambient scope is the
   * session fallback while the owner's own scope differs — the mismatched-ambient case.
   */
  readonly ambient?: 'owner' | 'session';
  /** Bare mode only: whether the surrounding tab counts as the shown one (default true). */
  readonly active?: boolean;
  readonly strict?: boolean;
  /** A harness the test already installed; the mount then installs no second mock. */
  readonly harness?: Harness;
  readonly spy?: SpyOptions;
}

/**
 * Mount the frame as a caller would: the owner factory runs HERE, outside React, once, on the
 * tab host's own scope (or the bare scope); the wrapper owns the controlled state.
 */
function mountFrame(over: MountOptions = {}): Mounted {
  if (over.harness === undefined) installHarness();
  const spy = makeSpy(over.spy);
  const allocator = makeAllocator();
  const client = createQueryClient();
  const tab = over.bare === true ? null : tabHost(TARGET);
  const bareScope = over.bare === true ? newScope(sessionScope()) : null;
  const ownerScope = tab !== null ? tab.scope : (bareScope?.scope ?? null);
  if (ownerScope === null) throw new Error('mountFrame needs a scope');
  let served: LiveRead<StatusReport> | undefined;
  const owner =
    over.withOwner === false
      ? null
      : createReadTabPreviewOwner({
          scope: ownerScope,
          target: TARGET,
          api: {
            clusterStatus: (target, id) => {
              const read = spy.api.clusterStatus(target, id);
              return read.then((answered) => {
                served = answered;
                return answered;
              });
            },
            clusterTop: spy.api.clusterTop,
            platformShow: spy.api.platformShow,
            readCancel: spy.api.readCancel,
            opStartNodeStatus: spy.api.opStartNodeStatus,
          },
          nextReadId: allocator.nextReadId,
          errorOf: uiErrorOf,
          onCancelError: (reason: unknown) => spy.cancelErrors.push(reason),
          onCleanupError: () => {},
          receiptNow: () => RECEIPT,
        });

  const holder = {
    current: {
      unlocked: over.unlocked ?? true,
      visibility: over.visibility ?? VISIBLE,
      active: over.active ?? true,
    },
  };

  function Wrapper() {
    const [section, setSection] = useState<Section>(over.section ?? 'overview');
    const [live, setLive] = useState(over.live ?? true);
    const [selected, setSelected] = useState<string | null>(null);
    const frame = (
      <ReadTabPreview
        owner={owner}
        unlocked={holder.current.unlocked}
        section={section}
        onSectionChange={setSection}
        live={live}
        onLiveChange={setLive}
        selectedNode={selected}
        onSelectNode={setSelected}
        now={NOW}
        lastContact={CONTACT}
        actions={{ retry: () => {}, doctor: () => {}, openTarget: () => {}, toolchain: () => {} }}
        visibility={holder.current.visibility}
        refresh="15"
        pauseHidden
      />
    );
    return (
      <QueryClientProvider client={client}>
        {tab !== null ? (
          <tab.Tab>{frame}</tab.Tab>
        ) : over.ambient === 'session' ? (
          <TabContext
            value={{
              tab: { key: 'tab-1', target: TARGET, section: 'target' },
              active: holder.current.active,
            }}
          >
            {frame}
          </TabContext>
        ) : (
          <ScopeContext.Provider value={ownerScope}>
            <TabContext
              value={{
                tab: { key: 'tab-1', target: TARGET, section: 'target' },
                active: holder.current.active,
              }}
            >
              {frame}
            </TabContext>
          </ScopeContext.Provider>
        )}
      </QueryClientProvider>
    );
  }

  const tree = () =>
    over.strict === true ? (
      <StrictMode>
        <Wrapper />
      </StrictMode>
    ) : (
      <Wrapper />
    );
  const view = render(tree());
  return {
    tab,
    bareScope,
    spy,
    owner,
    client,
    servedStatus: () => served,
    rerender: (change = {}) => {
      holder.current = { ...holder.current, ...change };
      view.rerender(tree());
    },
  };
}

const countReads = (spy: Spy, kind: Kind): number =>
  spy.reads.filter((read) => read.kind === kind).length;

function inspectionCard(): HTMLElement {
  const heading = screen.getByRole('heading', { name: 'Node inspection' });
  const card = heading.closest('section');
  if (card === null) throw new Error('the Node inspection card renders');
  return card;
}

async function clickSection(name: 'Overview' | 'Nodes' | 'Platform'): Promise<void> {
  const user = userEvent.setup();
  await user.click(screen.getByRole('radio', { name }));
}

afterEach(async () => {
  cleanup();
  await settleIpc();
  resetOperations();
  clearMocks();
});

describe('ReadTabPreview', () => {
  test('each section reads exactly its own kinds over one shared Top, and the cached status is the status query’s own data', async () => {
    const harness = installHarness();
    const frame = mountFrame({
      harness,
      spy: {
        start: () => Promise.resolve(harness.newOperation([finishedWith('node-active-full')])),
      },
    });
    const host = frame.owner?.nodeHost;
    await until(
      'the Overview’s own two reads',
      () => countReads(frame.spy, 'status') === 1 && countReads(frame.spy, 'top') === 1,
    );
    expect(countReads(frame.spy, 'platform')).toBe(0);
    expect(frame.spy.reads.every((read) => read.target === TARGET)).toBe(true);

    await clickSection('Nodes');
    await until(
      'the node inspection settles',
      () => host?.snapshot().inspection.phase.kind === 'settled',
    );
    expect(within(inspectionCard()).getByText('Active (4G)')).toBeDefined();
    // The shared Top is still one query across Overview↔Nodes, and Nodes polls no status.
    expect(countReads(frame.spy, 'status')).toBe(1);
    expect(countReads(frame.spy, 'top')).toBe(1);
    expect(countReads(frame.spy, 'platform')).toBe(0);
    expect(frame.spy.nodeStarts).toEqual([TARGET]);

    await clickSection('Platform');
    await until('the platform read', () => countReads(frame.spy, 'platform') === 1);
    expect(countReads(frame.spy, 'status')).toBe(1);
    expect(countReads(frame.spy, 'top')).toBe(1);
    // The Platform page starts no second node check and no second status poll.
    expect(frame.spy.nodeStarts).toEqual([TARGET]);

    // The cached status IS the status query's own data object — no clone, no second observer.
    const cached = frame.client.getQueryData<LiveRead<StatusReport>>(['live', TARGET, 'status']);
    expect(cached).not.toBeUndefined();
    expect(cached).toBe(frame.servedStatus());
  });

  test('the Live switch off still lets the manual Refresh refresh the section shown, and no node operation ever starts', async () => {
    const frame = mountFrame();
    await until('the first reads', () => countReads(frame.spy, 'status') === 1);
    const user = userEvent.setup();
    await user.click(screen.getByRole('switch', { name: 'Live' }));
    expect(screen.getByRole('switch', { name: 'Paused' }).getAttribute('aria-checked')).toBe(
      'false',
    );
    await user.click(screen.getByRole('button', { name: 'Refresh' }));
    await until(
      'the manual refresh of the shown section',
      () => countReads(frame.spy, 'status') === 2 && countReads(frame.spy, 'top') === 2,
    );
    expect(countReads(frame.spy, 'platform')).toBe(0);
    expect(frame.spy.nodeStarts).toEqual([]);
  });

  test('the first shown Nodes asks once and says starting honestly; an explicit inspection Refresh adds exactly one more and keeps the old result through a refusal and a cancellation', async () => {
    const harness = installHarness();
    const startGate = deferred<OpId>();
    const frame = mountFrame({ harness, spy: { start: () => startGate.promise } });
    const host = frame.owner?.nodeHost;
    await clickSection('Nodes');
    await until('the one start ask', () => frame.spy.nodeStarts.length === 1);
    await until('the local starting marker', () => host?.snapshot().starting === true);
    let card = inspectionCard();
    expect(within(card).getByText('Starting inspection…')).toBeDefined();
    expect(within(card).queryByText('Not checked yet.')).toBeNull();
    expect(
      (within(card).getByRole('button', { name: 'Refresh' }) as HTMLButtonElement).disabled,
    ).toBe(true);

    // The start answers and the genuine fixture completes the run: settled, exactly once.
    startGate.resolve(harness.newOperation([finishedWith('node-active-full')]));
    await until(
      'the inspection settles',
      () => host?.snapshot().inspection.phase.kind === 'settled',
    );
    expect(within(inspectionCard()).getByText('Active (4G)')).toBeDefined();
    expect(frame.spy.nodeStarts).toEqual([TARGET]);

    // Hide, show and section cycles: no second ask, no dispose of the host, and the kept
    // result survives the hidden layout unchanged.
    frame.tab?.hide();
    frame.tab?.show();
    await clickSection('Overview');
    await clickSection('Nodes');
    expect(frame.spy.nodeStarts).toEqual([TARGET]);
    expect(within(inspectionCard()).getByText('Active (4G)')).toBeDefined();

    // An explicit inspection Refresh whose start the wire refuses: the honest failed phase,
    // and the retained previous result with its original receipt time.
    const user = userEvent.setup();
    frame.spy.answers.start = () =>
      Promise.reject(uiError('node_start_refused', 'the node status start was refused'));
    await user.click(within(inspectionCard()).getByRole('button', { name: 'Refresh' }));
    await until(
      'the refused start shows failed',
      () => host?.snapshot().inspection.phase.kind === 'failed',
    );
    expect(frame.spy.nodeStarts).toHaveLength(2);
    card = inspectionCard();
    expect((card.textContent ?? '').includes('the node status start was refused')).toBe(true);
    expect(within(card).getByText('Previous result')).toBeDefined();
    expect((card.textContent ?? '').includes(new Date(RECEIPT).toISOString())).toBe(true);

    // A second explicit refresh whose run the store cancels: the phase is honest, the result stays.
    frame.spy.answers.start = () => Promise.resolve(harness.newOperation([cancelledEvent()]));
    await user.click(within(inspectionCard()).getByRole('button', { name: 'Refresh' }));
    await until(
      'the cancellation shows',
      () => host?.snapshot().inspection.phase.kind === 'cancelled',
    );
    expect(frame.spy.nodeStarts).toHaveLength(3);
    expect(within(inspectionCard()).getByText('Previous result')).toBeDefined();
  });

  test('a minimized window never starts the first SSH check; a visible one starts it exactly once', async () => {
    const frame = mountFrame({
      section: 'nodes',
      visibility: { visible: true, minimized: true },
    });
    await settleIpc();
    expect(frame.spy.nodeStarts).toEqual([]);
    frame.rerender({ visibility: { visible: true, minimized: null } });
    await until('the once start', () => frame.spy.nodeStarts.length === 1);
    await settleIpc();
    expect(frame.spy.nodeStarts).toEqual([TARGET]);
  });

  test('a hidden new-unlock tab starts no SSH until its Nodes page is actually shown', async () => {
    const frame = mountFrame({ bare: true, active: false, section: 'nodes' });
    await settleIpc();
    expect(frame.spy.nodeStarts).toEqual([]);
    frame.rerender({ active: true });
    await until('the once start when shown', () => frame.spy.nodeStarts.length === 1);
    await settleIpc();
    expect(frame.spy.nodeStarts).toEqual([TARGET]);
  });

  test('StrictMode double renders construct no second lifetime and start no second operation', async () => {
    const harness = installHarness();
    const frame = mountFrame({
      harness,
      strict: true,
      spy: {
        start: () => Promise.resolve(harness.newOperation([finishedWith('node-active-full')])),
      },
    });
    const host = frame.owner?.nodeHost;
    await clickSection('Nodes');
    await until(
      'the inspection settles',
      () => host?.snapshot().inspection.phase.kind === 'settled',
    );
    expect(frame.spy.nodeStarts).toEqual([TARGET]);
    await settleIpc();
    expect(frame.spy.nodeStarts).toEqual([TARGET]);
  });

  test('a scope end closes every read and drops the host synchronously; nothing starts after it', async () => {
    const harness = installHarness();
    const frame = mountFrame({
      harness,
      bare: true,
      section: 'nodes',
      spy: {
        start: () => Promise.resolve(harness.newOperation([finishedWith('node-active-full')])),
      },
    });
    const host = frame.owner?.nodeHost;
    await until(
      'the inspection settles',
      () => host?.snapshot().inspection.phase.kind === 'settled',
    );
    expect(frame.spy.nodeStarts).toEqual([TARGET]);
    const scope = frame.bareScope;
    if (scope === null) throw new Error('the bare scope exists');
    act(() => scope.end());
    // The host dropped synchronously with the scope: the snapshot is already the reset idle
    // view — no starting marker, no retained result.
    expect(host?.snapshot().starting).toBe(false);
    expect(host?.snapshot().inspection.phase.kind).toBe('idle');
    expect(host?.snapshot().inspection.lastCompleted).toBeNull();
    // The closed owner answers nothing: the pending panel shows and no old Core fact or
    // inspection card survives in the DOM.
    expect(screen.getByText('Reading the nodes and resources…')).toBeDefined();
    expect(screen.queryByRole('heading', { name: 'Node inspection' })).toBeNull();
    expect(screen.queryByText('Active (4G)')).toBeNull();
    expect(screen.queryByText('Previous result')).toBeNull();
    expect((screen.getByRole('button', { name: 'Refresh' }) as HTMLButtonElement).disabled).toBe(
      true,
    );
    // The disabled global Refresh and the host's retained command start nothing at all.
    const user = userEvent.setup();
    await user.click(screen.getByRole('button', { name: 'Refresh' }));
    host?.refresh();
    await settleIpc();
    expect(frame.spy.nodeStarts).toEqual([TARGET]);
    expect(countReads(frame.spy, 'top')).toBe(1);
  });

  test('locked or ownerless, the frame mounts nothing and reads nothing; opening the gate is what starts the reads', async () => {
    const frame = mountFrame({ unlocked: false });
    await settleIpc();
    expect(document.body.textContent).toBe('');
    expect(frame.spy.reads).toEqual([]);
    expect(frame.spy.nodeStarts).toEqual([]);
    frame.rerender({ unlocked: true });
    await until(
      'the reads begin only after the gate opens',
      () => countReads(frame.spy, 'status') === 1,
    );
  });

  test('a non-reached primary hides every Core fact on all three pages; the shown Nodes still asks its one guarded open and no more', async () => {
    const refusedStatus = statusFixture('status-ctor-failed');
    const refusedTop = topFixture('top-ctor-failed');
    const refusedPlatform = platformFixture('platform-ctor-failed');
    const failedMessage = (read: LiveRead<StatusReport | TopRead | PlatformReport>): string => {
      const reach = read.reach;
      if (reach.status !== 'failed') throw new Error('the ctor-failed fixture’s reach is failed');
      return reach.error.message;
    };
    const message = failedMessage(refusedStatus);
    const frame = mountFrame({
      spy: {
        status: () => Promise.resolve(refusedStatus),
        top: () => Promise.resolve(refusedTop),
        platform: () => Promise.resolve(refusedPlatform),
      },
    });
    await until('the overview gate read', () => countReads(frame.spy, 'status') === 1);
    expect(screen.getByRole('heading', { name: `Couldn’t read ${TARGET}` })).toBeDefined();
    expect(screen.getByText(message)).toBeDefined();
    await clickSection('Nodes');
    await until('the top gate read', () => countReads(frame.spy, 'top') === 1);
    await settleIpc();
    // The frame does not read reach tags: the shown Nodes page's one guarded ask happens even
    // under the failed primary, and the pure screen's own B78 gate hides every inspection and
    // cached fact — the panel is the access state, no card, no result, no node facts.
    expect(frame.spy.nodeStarts).toEqual([TARGET]);
    expect(document.body.textContent ?? '').not.toContain('Node inspection');
    expect(document.body.textContent ?? '').not.toContain('Previous result');
    expect(document.body.textContent ?? '').not.toContain('solo-1');
    expect(screen.getByRole('heading', { name: `Couldn’t read ${TARGET}` })).toBeDefined();
    // No second ask from a rerender, a live Refresh or the Platform page.
    frame.rerender();
    const user = userEvent.setup();
    await user.click(screen.getByRole('button', { name: 'Refresh' }));
    await settleIpc();
    expect(frame.spy.nodeStarts).toEqual([TARGET]);
    await clickSection('Platform');
    await until('the platform gate read', () => countReads(frame.spy, 'platform') === 1);
    expect(screen.getByRole('heading', { name: `Couldn’t read ${TARGET}` })).toBeDefined();
    expect(countReads(frame.spy, 'status')).toBe(1);
    expect(frame.spy.nodeStarts).toEqual([TARGET]);
  });

  test('a refused read_cancel goes to the owner’s sink, unmodified and unswallowed', async () => {
    const refusal = new Error('read_cancel refused by the wire');
    const frame = mountFrame({
      spy: {
        refuseCancelWith: refusal,
        status: () => new Promise<LiveRead<StatusReport>>(() => {}),
        top: () => new Promise<LiveRead<TopRead>>(() => {}),
      },
    });
    await until(
      'both reads in flight',
      () => countReads(frame.spy, 'status') === 1 && countReads(frame.spy, 'top') === 1,
    );
    frame.tab?.hide();
    await until('the refused cancels land in the sink', () => frame.spy.cancelErrors.length === 2);
    expect(frame.spy.cancelErrors[0]).toBe(refusal);
    expect(frame.spy.cancelErrors[1]).toBe(refusal);
  });

  test('one accessible control set serves every page, with the preview’s own wrapping selector', async () => {
    const frame = mountFrame();
    await until('the first reads', () => countReads(frame.spy, 'status') === 1);
    expect(screen.getAllByRole('radiogroup', { name: 'Section' })).toHaveLength(1);
    expect(screen.getByRole('radio', { name: 'Overview' }).getAttribute('aria-checked')).toBe(
      'true',
    );
    expect(screen.getByRole('switch', { name: 'Live' }).getAttribute('aria-checked')).toBe('true');
    expect(screen.getByRole('button', { name: 'Refresh' })).toBeDefined();
    expect(document.querySelectorAll('.read-tab-preview-controls')).toHaveLength(1);
    expect(document.querySelector('.read-tab-preview-polling')?.textContent).toBe('Polling');
    await clickSection('Nodes');
    await clickSection('Platform');
    expect(document.querySelectorAll('.read-tab-preview-controls')).toHaveLength(1);
    expect(screen.getAllByRole('radiogroup', { name: 'Section' })).toHaveLength(1);
    expect(screen.getByRole('radio', { name: 'Platform' }).getAttribute('aria-checked')).toBe(
      'true',
    );
  });

  test('the owner scope owns the reads: an ended owner scope closes them while the ambient session scope lives', async () => {
    const harness = installHarness();
    const frame = mountFrame({
      harness,
      bare: true,
      ambient: 'session',
      section: 'nodes',
      spy: {
        start: () => Promise.resolve(harness.newOperation([finishedWith('node-active-full')])),
      },
    });
    const host = frame.owner?.nodeHost;
    await until(
      'the inspection settles',
      () => host?.snapshot().inspection.phase.kind === 'settled',
    );
    expect(countReads(frame.spy, 'top')).toBe(1);
    const scope = frame.bareScope;
    if (scope === null) throw new Error('the bare scope exists');
    act(() => scope.end());
    // The reads belong to the owner's own scope, not to the ambient one the frame happened to
    // render under: the owner scope's end closes them although the ambient scope lives on.
    expect(host?.snapshot().starting).toBe(false);
    expect(host?.snapshot().inspection.lastCompleted).toBeNull();
    expect(screen.getByText('Reading the nodes and resources…')).toBeDefined();
    expect((screen.getByRole('button', { name: 'Refresh' }) as HTMLButtonElement).disabled).toBe(
      true,
    );
    await settleIpc();
    expect(frame.spy.nodeStarts).toEqual([TARGET]);
    expect(countReads(frame.spy, 'top')).toBe(1);
  });

  test('a retained inspection Refresh cannot start under a hidden or minimized window, and the host keeps its result', async () => {
    const harness = installHarness();
    const startGate = deferred<OpId>();
    const frame = mountFrame({
      harness,
      section: 'nodes',
      spy: { start: () => startGate.promise },
    });
    const host = frame.owner?.nodeHost;
    await until('the one ask', () => frame.spy.nodeStarts.length === 1);
    startGate.resolve(harness.newOperation([finishedWith('node-active-full')]));
    await until(
      'the inspection settles',
      () => host?.snapshot().inspection.phase.kind === 'settled',
    );
    const user = userEvent.setup();
    frame.rerender({ visibility: { visible: false, minimized: null } });
    await user.click(within(inspectionCard()).getByRole('button', { name: 'Refresh' }));
    frame.rerender({ visibility: { visible: true, minimized: true } });
    await user.click(within(inspectionCard()).getByRole('button', { name: 'Refresh' }));
    await settleIpc();
    expect(frame.spy.nodeStarts).toEqual([TARGET]);
    // The host was never disposed by the hidden layouts: showing again shows the kept result.
    frame.rerender({ visibility: VISIBLE });
    expect(within(inspectionCard()).getByText('Active (4G)')).toBeDefined();
    expect(frame.spy.nodeStarts).toEqual([TARGET]);
  });
});
