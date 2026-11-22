// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Overview drill-through (WI-964, WI-973) over the generated fixture packs only: a
// node-name action on Overview's own Nodes table moves this SAME controlled tab to the Nodes
// section with that node selected (the non-first node of a genuine multi-node read included)
// — the frame's one navigation; every generic section move is the caller's controlled prop
// (the real Shell sidebar), so the platform leg is mounted on Platform directly and starts
// only its own read. The navigation itself starts no query and no operation; the shown Nodes
// page's own guarded host ask stays the only node start. The owner is built by the explicit
// factory outside React, the wrapper owns the controlled section/live/selection state as a
// caller would, the answers are fresh clones of the packs' own genuine LiveRead objects over
// the real port and host, and every wait is an event the test drives — a read count, a
// controller phase — never a timer.
import { afterEach, describe, expect, test } from 'bun:test';
import { QueryClientProvider } from '@tanstack/react-query';
import { clearMocks } from '@tauri-apps/api/mocks';
import { act, cleanup, render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { useState } from 'react';
import { uiErrorOf } from '../../ipc/api';
import { D5_MATRIX_FIXTURES } from '../../ipc/generated/fixtures/d5-matrix';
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
import { type Harness, installHarness } from '../../test/ipc';
import { settleIpc, until } from '../../test/settle';
import { tabHost } from '../../test/tab';
import {
  createReadTabPreviewOwner,
  ReadTabPreview,
  type ReadTabPreviewApi,
  type ReadTabPreviewOwner,
} from './ReadTabPreview';

const pack = H1_SCREEN_FIXTURES;
const D5 = D5_MATRIX_FIXTURES;
const TARGET = pack.target;
const NOW = pack.at + 90_000;
const CONTACT = pack.at - 90_000;
const RECEIPT = pack.at;
const VISIBLE: WindowVisibility = { visible: true, minimized: null };

type Section = 'overview' | 'nodes' | 'platform';
type ScopeHandle = ReturnType<typeof newScope>;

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

/** Fresh clones of the genuine generated answers; the packs' own objects are never handed out. */
const statusFixture = (): LiveRead<StatusReport> => structuredClone(pack.status['status-healthy']);
const measuredTopFixture = (): LiveRead<TopRead> =>
  structuredClone(pack.top['top-measured-with-other']);
const multiNodeTopFixture = (): LiveRead<TopRead> =>
  structuredClone(D5.top['top-multi-node-second-unmeasured']);
const platformFixture = (): LiveRead<PlatformReport> =>
  structuredClone(pack.platform['platform-stack']);

interface Spy {
  readonly api: ReadTabPreviewApi;
  readonly reads: Array<{ kind: 'status' | 'top' | 'platform'; target: string; id: ReadId }>;
  readonly nodeStarts: string[];
}

interface SpyOptions {
  readonly status?: () => Promise<LiveRead<StatusReport>>;
  readonly top?: () => Promise<LiveRead<TopRead>>;
  readonly platform?: () => Promise<LiveRead<PlatformReport>>;
  readonly start?: () => Promise<OpId>;
}

/** A local transport mock: the frozen method signatures, every ask recorded, no wire anywhere. */
function makeSpy(over: SpyOptions = {}): Spy {
  const reads: Spy['reads'] = [];
  const nodeStarts: string[] = [];
  const api: ReadTabPreviewApi = {
    clusterStatus: (target, id) => {
      reads.push({ kind: 'status', target, id });
      return over.status?.() ?? Promise.resolve(statusFixture());
    },
    clusterTop: (target, id) => {
      reads.push({ kind: 'top', target, id });
      return over.top?.() ?? Promise.resolve(measuredTopFixture());
    },
    platformShow: (target, id) => {
      reads.push({ kind: 'platform', target, id });
      return over.platform?.() ?? Promise.resolve(platformFixture());
    },
    readCancel: () => Promise.resolve(),
    opStartNodeStatus: (target) => {
      nodeStarts.push(target);
      return over.start?.() ?? Promise.reject(new Error('no node start in this test'));
    },
  };
  return { api, reads, nodeStarts };
}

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

interface MountOptions {
  readonly status?: () => Promise<LiveRead<StatusReport>>;
  readonly top?: () => Promise<LiveRead<TopRead>>;
  readonly start?: () => Promise<OpId>;
  /** The app overlay's blocked flag, as the frame itself takes it. */
  readonly interactionBlocked?: boolean;
  /** The controlled section the caller starts the tab on (default overview). */
  readonly section?: Section;
  /** Bare mode: the owner's scope through ScopeContext and an explicit TabContext, no Activity. */
  readonly bare?: boolean;
  readonly harness?: Harness;
}

interface Mounted {
  readonly spy: Spy;
  readonly bareScope: ScopeHandle | null;
  readonly owner: ReadTabPreviewOwner | null;
}

/**
 * Mount the frame as a caller would: the owner factory runs HERE, outside React, once, on the
 * tab host's own scope (or the bare scope); the wrapper owns the controlled state.
 */
function mountDrill(over: MountOptions = {}): Mounted {
  const harness = over.harness ?? installHarness();
  const spy = makeSpy({
    ...(over.status !== undefined && { status: over.status }),
    ...(over.top !== undefined && { top: over.top }),
    start:
      over.start ??
      (() => Promise.resolve(harness.newOperation([finishedWith('node-active-full')]))),
  });
  const allocator = makeAllocator();
  const client = createQueryClient();
  const tab = over.bare === true ? null : tabHost(TARGET);
  const bareScope = over.bare === true ? newScope(sessionScope()) : null;
  const ownerScope = tab !== null ? tab.scope : (bareScope?.scope ?? null);
  if (ownerScope === null) throw new Error('mountDrill needs a scope');
  const owner = createReadTabPreviewOwner({
    scope: ownerScope,
    target: TARGET,
    api: spy.api,
    nextReadId: allocator.nextReadId,
    errorOf: uiErrorOf,
    onCancelError: () => {},
    onCleanupError: () => {},
    receiptNow: () => RECEIPT,
  });

  const holder = { current: { blocked: over.interactionBlocked ?? false, active: true } };

  function Wrapper() {
    const [section, setSection] = useState<Section>(over.section ?? 'overview');
    const [live, setLive] = useState(true);
    const [selected, setSelected] = useState<string | null>(null);
    const frame = (
      <ReadTabPreview
        owner={owner}
        unlocked
        section={section}
        onSectionChange={setSection}
        live={live}
        onLiveChange={setLive}
        selectedNode={selected}
        onSelectNode={setSelected}
        now={NOW}
        lastContact={CONTACT}
        actions={{ retry: () => {}, doctor: () => {}, openTarget: () => {}, toolchain: () => {} }}
        visibility={VISIBLE}
        refresh="15"
        pauseHidden
        interactionBlocked={holder.current.blocked}
      />
    );
    return (
      <QueryClientProvider client={client}>
        {tab !== null ? (
          <tab.Tab>{frame}</tab.Tab>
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

  render(<Wrapper />);
  return { spy, bareScope, owner };
}

const countReads = (spy: Spy, kind: 'status' | 'top' | 'platform'): number =>
  spy.reads.filter((read) => read.kind === kind).length;

afterEach(async () => {
  cleanup();
  await settleIpc();
  resetOperations();
  clearMocks();
});

describe('Overview drill-through', () => {
  test('choosing a node by name opens the actual Nodes section with that node selected — the non-first node included', async () => {
    const harness = installHarness();
    const frame = mountDrill({ harness, top: () => Promise.resolve(multiNodeTopFixture()) });
    const host = frame.owner?.nodeHost;
    await until(
      'the overview reads',
      () => countReads(frame.spy, 'status') === 1 && countReads(frame.spy, 'top') === 1,
    );
    const table = screen.getByRole('table', { name: 'Nodes' });
    expect((table.textContent ?? '').includes('solo-2')).toBe(true);
    const user = userEvent.setup();
    await user.click(screen.getByRole('button', { name: 'solo-2' }));
    // The SAME tab now shows Nodes, and the caller's controlled selection carries solo-2:
    // the frame renders no section picker (the Shell sidebar owns generic moves), so the
    // Nodes page's own heading and its node chooser carry the fact.
    expect(screen.getByRole('heading', { level: 1, name: 'Nodes' })).toBeDefined();
    await until(
      'the shown Nodes page asks its one guarded open',
      () => frame.spy.nodeStarts.length === 1,
    );
    expect(frame.spy.nodeStarts).toEqual([TARGET]);
    expect(screen.getByRole('radio', { name: 'solo-2' }).getAttribute('aria-checked')).toBe('true');
    await until(
      'the inspection settles',
      () => host?.snapshot().inspection.phase.kind === 'settled',
    );
    // The navigation itself created no query and no operation: still one status, one top,
    // no platform read, and exactly one node start — the shown page's own guarded ask.
    expect(countReads(frame.spy, 'status')).toBe(1);
    expect(countReads(frame.spy, 'top')).toBe(1);
    expect(countReads(frame.spy, 'platform')).toBe(0);
  });

  test('the controlled Platform section reads only its own kind, and the frame invents no platform route', async () => {
    // Generic section moves are the Shell sidebar's alone (WI-973): the caller mounts the
    // tab on Platform directly, and the frame starts nothing but the platform read.
    const frame = mountDrill({ section: 'platform' });
    await until('the platform read', () => countReads(frame.spy, 'platform') === 1);
    expect(screen.getByRole('heading', { level: 1, name: 'Platform' })).toBeDefined();
    // The platform page polls only its own kind: no status poll, no top, no node start.
    expect(countReads(frame.spy, 'status')).toBe(0);
    expect(countReads(frame.spy, 'top')).toBe(0);
    expect(frame.spy.nodeStarts).toEqual([]);
    // No orphaned generic control either: the removed Platform detail action stays gone.
    expect(screen.queryByRole('button', { name: 'Platform details' })).toBeNull();
  });

  test('a blocked interaction leaves the drill-through inert, and an ended owner scope removes the actions with the facts', async () => {
    const frame = mountDrill({ bare: true, interactionBlocked: true });
    await until('the overview reads', () => countReads(frame.spy, 'status') === 1);
    const user = userEvent.setup();
    // Blocked: the action renders but answers nothing — no navigation, no node start.
    await user.click(screen.getByRole('button', { name: 'solo-1' }));
    expect(screen.getByRole('heading', { level: 1, name: 'Overview' })).toBeDefined();
    expect(frame.spy.nodeStarts).toEqual([]);
    // The owner scope's end closes the reads: the report and its actions leave the DOM
    // together, so a retained action can neither navigate nor start anything.
    const scope = frame.bareScope;
    if (scope === null) throw new Error('the bare scope exists');
    act(() => scope.end());
    expect(screen.getByText('Reading status…')).toBeDefined();
    expect(screen.queryByRole('button', { name: 'solo-1' })).toBeNull();
    expect(screen.queryByRole('button', { name: 'Platform details' })).toBeNull();
    await settleIpc();
    expect(frame.spy.nodeStarts).toEqual([]);
    expect(countReads(frame.spy, 'status')).toBe(1);
  });
});
