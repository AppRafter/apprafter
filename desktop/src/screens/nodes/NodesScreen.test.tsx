// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Nodes page (WI-673) against the generated H1 fixture pack only: the named top and
// status fixtures narrow through their own LiveRead guards, the four node outcomes stay the
// pack's own completed `Outcome<NodeStatus>` values (a guard narrows, nothing is rebuilt),
// and every id list is asserted equal to Object.keys of its pack map, so a future fixture
// addition can never silently drop coverage. No envelope, report, error or outcome object is
// ever built here — the only literals are the screen's local UI phase metadata, the spies,
// machineSku:null, and the focused pack-derived variants that replace exactly the node list
// under test (every other fact stays the pack's own). The clock is a fixed offset from the
// pack's own receipt time, never wall time, and no test starts, subscribes to or cancels any
// operation.
import { describe, expect, mock, test } from 'bun:test';
import { render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import type { ReactNode } from 'react';
import { formatBytes, formatCpu } from '../../components/resourceQuantity';
import { D5_MATRIX_FIXTURES } from '../../ipc/generated/fixtures/d5-matrix';
import { D5_REACH_FIXTURES } from '../../ipc/generated/fixtures/d5-reach';
import { H1_SCREEN_FIXTURES } from '../../ipc/generated/fixtures/h1-screens';
import type { LiveRead } from '../../ipc/generated/LiveRead';
import type { NodeStatus } from '../../ipc/generated/NodeStatus';
import type { Outcome } from '../../ipc/generated/Outcome';
import type { TopRead } from '../../ipc/generated/TopRead';
import type { TopReport } from '../../ipc/generated/TopReport';
import { decodeNodeOutcome } from '../../ipc/nodeOutcome';
import type { AccessActions } from '../access/AccessState';
import { type NodeInspectionView, NodesScreen, type NodesScreenProps } from './NodesScreen';

const pack = H1_SCREEN_FIXTURES;

type StatusFixtureId = keyof typeof pack.status;
type TopFixtureId = keyof typeof pack.top;
type NodeFixtureId = keyof typeof pack.node;

// The clock the page is given: fixed offsets from the pack's own receipt time, never wall time.
const NOW = pack.at + 90_000;
const LATER = pack.at + 172_800_000;
const CONTACT = pack.at - 90_000;

/** Every top catalog id in the pack, read from it — the absences included. */
const TOP_IDS: readonly TopFixtureId[] = [
  'top-cpu-overcommitted',
  'top-measured-with-other',
  'top-unmeasured-with-other',
  'top-not-ready-cordoned',
  'top-no-nodes',
  'top-no-node-list',
  'top-forbidden',
  'top-ctor-failed',
  'top-ctor-no-cluster-not-cached',
  'top-ctor-no-cluster-not-provisioned',
  'top-ctor-store-refused',
  'top-ctor-tool-missing',
  'top-store-refused',
  'top-unauthorized',
  'top-unreachable',
];

/** Every node outcome id in the pack — the D.5 lifecycle's own four answers. */
const NODE_IDS: readonly NodeFixtureId[] = [
  'node-active-full',
  'node-api-active-ssh-unavailable',
  'node-kube-unavailable-ssh-active',
  'node-no-address',
];

/** A closed-key lookup: an id outside the pack's own map fails to compile, never invents. */
function statusReadOf(id: StatusFixtureId) {
  const read = pack.status[id];
  if (read === undefined) throw new Error(`${id} is a status catalog id`);
  return read;
}

function topReadOf(id: TopFixtureId) {
  const read = pack.top[id];
  if (read === undefined) throw new Error(`${id} is a top catalog id`);
  return read;
}

/**
 * A focused variant of the pack's own reached top read: every fact stays the pack's, and only
 * the node list under test is replaced. No fixture is rewritten and nothing is invented — the
 * variant exists so the empty-list branch the catalog has no fixture of its own for still runs
 * against pack facts.
 */
function topVariantOf(id: TopFixtureId, nodes: TopReport['nodes']): LiveRead<TopRead> {
  const read = topReadOf(id);
  if (read.reach.status !== 'reached') throw new Error(`${id} is a reached read`);
  if (read.report === null || read.report.status !== 'report') {
    throw new Error(`${id} carries a report`);
  }
  const report: TopReport = { ...read.report.report, nodes };
  return { ...read, report: { ...read.report, report } };
}

function nodeOutcomeOf(id: NodeFixtureId): Outcome<NodeStatus> {
  const outcome = pack.node[id];
  if (outcome === undefined) throw new Error(`${id} is a node catalog id`);
  return outcome;
}

/** Narrows the pack's own completed outcome; the same object comes back, never a rebuild. */
function completedOutcome(
  outcome: Outcome<NodeStatus>,
): Extract<Outcome<NodeStatus>, { status: 'completed' }> {
  if (outcome.status !== 'completed') throw new Error('the fixture outcome is completed');
  return outcome;
}

/** A completed inspection snapshot whose result is the genuine fixture outcome. */
function inspectionOf(id: NodeFixtureId, at = pack.at): NodeInspectionView {
  return {
    target: pack.target,
    phase: { kind: 'settled', id: 41 },
    lastCompleted: { at, outcome: completedOutcome(nodeOutcomeOf(id)) },
  };
}

// The D.5 matrix pack (WI-686): its receipt epoch equals the H1 pack's, so NOW/LATER/CONTACT
// age both. Its node outcomes pass through the canonical cast-free decoder, which returns the
// pack's own completed object unchanged — never a rebuild. No envelope, report or outcome is
// ever built here, and no D5 fixture is modified.
const D5 = D5_MATRIX_FIXTURES;

type D5StatusFixtureId = keyof typeof D5.status;
type D5NodeFixtureId = keyof typeof D5.node;

/** A closed-key lookup: an id outside the D5 pack's own status map fails to compile. */
function d5StatusReadOf(id: D5StatusFixtureId) {
  const read = D5.status[id];
  if (read === undefined) throw new Error(`${id} is a D5 status catalog id`);
  return read;
}

function d5NodeOutcomeOf(id: D5NodeFixtureId): Outcome<NodeStatus> {
  const outcome = D5.node[id];
  if (outcome === undefined) throw new Error(`${id} is a D5 node catalog id`);
  return outcome;
}

/** The canonical cast-free decoder narrows the pack's own completed outcome: same object in, same object out. */
function d5CompletedOutcomeOf(
  id: D5NodeFixtureId,
): Extract<Outcome<NodeStatus>, { status: 'completed' }> {
  const decoded = decodeNodeOutcome(d5NodeOutcomeOf(id));
  if (decoded.status !== 'completed') throw new Error(`${id} is a completed D5 node outcome`);
  return decoded;
}

/** A completed inspection snapshot whose result is the genuine D5 fixture outcome. */
function d5InspectionOf(id: D5NodeFixtureId, at = D5.at): NodeInspectionView {
  return {
    target: pack.target,
    phase: { kind: 'settled', id: 42 },
    lastCompleted: { at, outcome: d5CompletedOutcomeOf(id) },
  };
}

/** The value cell of the one row carrying this exact label inside one card. */
function rowValueOf(card: HTMLElement, label: string): string {
  for (const row of Array.from(card.querySelectorAll('.row'))) {
    if (row.querySelector('.row-label')?.textContent === label) {
      const value = row.querySelector('.row-value')?.textContent;
      if (value !== null && value !== undefined) return value;
    }
  }
  throw new Error(`the ${label} row renders`);
}

const actions = (): AccessActions => ({
  retry: mock(),
  doctor: mock(),
  openTarget: mock(),
  toolchain: mock(),
});

function renderNodes(props: {
  topRead: NodesScreenProps['topRead'];
  cachedStatus?: NodesScreenProps['cachedStatus'];
  selectedNode?: string | null;
  inspection?: NodeInspectionView;
  inspectionStarting?: boolean;
  target?: string;
  now?: number;
  liveControl?: ReactNode;
}) {
  const acts = actions();
  const select = mock();
  const refresh = mock();
  const base: NodesScreenProps = {
    target: props.target ?? pack.target,
    now: props.now ?? NOW,
    lastContact: CONTACT,
    actions: acts,
    topRead: props.topRead,
    machineSku: null,
    cachedStatus: props.cachedStatus ?? null,
    selectedNode: props.selectedNode ?? null,
    onSelectNode: select,
    inspection: props.inspection ?? {
      target: pack.target,
      phase: { kind: 'idle' },
      lastCompleted: null,
    },
    ...(props.inspectionStarting !== undefined && {
      inspectionStarting: props.inspectionStarting,
    }),
    onRefreshInspection: refresh,
    liveControl: props.liveControl,
  };
  const view = render(<NodesScreen {...base} />);
  const rerender = (overrides: Partial<typeof base>) =>
    view.rerender(<NodesScreen {...base} {...overrides} />);
  return { acts, select, refresh, view, rerender };
}

function cardOf(title: string): HTMLElement {
  const card = screen.getByRole('heading', { name: title }).closest('section');
  if (card === null) throw new Error(`the ${title} card renders`);
  return card;
}

/** The row's full text: cells join without separators, so the expected string joins too. */
function rowText(table: HTMLElement, index: number): string {
  const row = within(table).getAllByRole('row')[index];
  if (row === undefined) throw new Error(`row ${index} renders`);
  return row.textContent ?? '';
}

describe('NodesScreen', () => {
  test('a pending primary top read hides even a completed inspection and a cached status', () => {
    const { select, refresh, view } = renderNodes({
      topRead: { status: 'pending' },
      cachedStatus: statusReadOf('status-healthy'),
      inspection: inspectionOf('node-active-full'),
    });
    expect(screen.getByRole('heading', { name: 'Reading the nodes and resources…' })).toBeDefined();
    expect(view.container.querySelector('.card')).toBeNull();
    expect(view.container.querySelector('.state-panel')).not.toBeNull();
    const text = view.container.textContent ?? '';
    expect(text).not.toContain('solo-1');
    expect(text).not.toContain('v1.35.5+k3s1');
    expect(text).not.toContain('Not signalled in cached status');
    expect(view.container.querySelectorAll('button')).toHaveLength(0);
    expect(select).not.toHaveBeenCalled();
    expect(refresh).not.toHaveBeenCalled();
  });

  test('the primary fence rejection hides every fact and calls nothing', () => {
    const { acts, select, refresh, view } = renderNodes({
      topRead: { status: 'error', error: pack.fence },
      cachedStatus: statusReadOf('status-healthy'),
      inspection: inspectionOf('node-active-full'),
    });
    expect(screen.getByRole('heading', { name: 'Live reads are off in this build' })).toBeDefined();
    const fenceText =
      'This development build reads clusters only of a store inside APPRAFTER_SANDBOX.';
    expect(screen.getByText(fenceText)).toBeDefined();
    expect(view.container.querySelector('.card')).toBeNull();
    expect(view.container.querySelectorAll('button')).toHaveLength(0);
    expect(view.container.textContent ?? '').not.toContain('solo-1');
    expect(acts.retry).not.toHaveBeenCalled();
    expect(acts.doctor).not.toHaveBeenCalled();
    expect(select).not.toHaveBeenCalled();
    expect(refresh).not.toHaveBeenCalled();
  });

  test('a generic rejected primary read is the couldn’t-read panel, and only its own callbacks answer', async () => {
    const failed = topReadOf('top-unreachable');
    if (failed.reach.status !== 'unreachable') throw new Error('the fixture’s read is unreachable');
    const { acts, select, refresh, view } = renderNodes({
      topRead: { status: 'error', error: failed.reach.error },
      cachedStatus: statusReadOf('status-healthy'),
      inspection: inspectionOf('node-active-full'),
    });
    expect(screen.getByRole('heading', { name: 'Couldn’t read fixture-prod' })).toBeDefined();
    expect(
      screen.getByText('the cluster API request failed (unreachable): no answer within 12 s'),
    ).toBeDefined();
    expect(view.container.querySelector('.card')).toBeNull();
    const user = userEvent.setup();
    await user.click(screen.getByRole('button', { name: 'Retry' }));
    await user.click(screen.getByRole('button', { name: 'Run doctor' }));
    expect(acts.retry).toHaveBeenCalledTimes(1);
    expect(acts.doctor).toHaveBeenCalledTimes(1);
    expect(select).not.toHaveBeenCalled();
    expect(refresh).not.toHaveBeenCalled();
  });

  test('every top catalog answer keys its own surface, and a non-reached cluster hides inspection and cache too', () => {
    // List exhaustion: the test's own id set is the pack's whole top map.
    const sortedTopIds: Array<string> = [...TOP_IDS].sort();
    expect(sortedTopIds).toEqual(Object.keys(pack.top).sort());
    const tags = new Set(TOP_IDS.map((id) => topReadOf(id).reach.status));
    const sortedTags: Array<string> = [...tags].sort();
    expect(sortedTags).toEqual(
      [
        'failed',
        'no_cluster',
        'reached',
        'store_refused',
        'tool_missing',
        'unauthorized',
        'unreachable',
      ].sort(),
    );
    // No impossible catalog answer is invented: the pack carries no top not-bootstrapped case.
    expect(Object.keys(pack.top).filter((id) => id.includes('not-bootstrapped'))).toEqual([]);
    for (const id of TOP_IDS) {
      const read = topReadOf(id);
      const { select, refresh, view } = renderNodes({ topRead: { status: 'ready', value: read } });
      const { container } = view;
      const text = container.textContent ?? '';
      if (read.reach.status !== 'reached') {
        expect(container.querySelector('.card'), id).toBeNull();
        expect(container.querySelector('.state-panel'), id).not.toBeNull();
        expect(text, id).not.toContain('solo-1');
        expect(text, id).not.toContain('Node inspection');
        expect(select, id).not.toHaveBeenCalled();
        expect(refresh, id).not.toHaveBeenCalled();
      } else if (read.report === null) {
        expect(text, id).toContain('No node and resource report in this read');
        expect(container.querySelector('.card'), id).toBeNull();
      } else if (read.report.status === 'no_nodes') {
        expect(text, id).toContain('No nodes in this cluster');
        expect(text, id).not.toContain('No node list in this read');
        expect(container.querySelector('.card'), id).toBeNull();
        expect(container.querySelector('.state-panel'), id).not.toBeNull();
      } else if (read.report.status === 'no_node_list') {
        expect(text, id).toContain('No node list in this read');
        expect(text, id).not.toContain('No nodes in this cluster');
        expect(container.querySelector('.card'), id).toBeNull();
        expect(container.querySelector('.state-panel'), id).not.toBeNull();
      } else {
        expect(container.querySelector('.card'), id).not.toBeNull();
        expect(within(container).getByRole('radiogroup', { name: 'Node' }), id).toBeDefined();
      }
      view.unmount();
    }
  });

  test('a measured node shows its machine facts and the raw six-number table', () => {
    const measured = topReadOf('top-measured-with-other');
    if (measured.report === null || measured.report.status !== 'report') {
      throw new Error('the fixture carries a node list');
    }
    const solo = measured.report.report.nodes[0];
    if (solo === undefined) throw new Error('the fixture carries solo-1');
    renderNodes({
      topRead: { status: 'ready', value: measured },
      cachedStatus: statusReadOf('status-healthy'),
    });
    const machine = cardOf('Machine');
    expect(machine.textContent ?? '').toContain('solo-1');
    expect(within(machine).getByText('Unknown')).toBeDefined();
    expect(within(machine).getByText(formatCpu(solo.cpu.capacity))).toBeDefined();
    expect(within(machine).getByText(formatBytes(solo.memory.capacity))).toBeDefined();
    expect(within(machine).getByText(formatBytes(solo.disk.capacity))).toBeDefined();
    const table = screen.getByRole('table', { name: 'solo-1' });
    expect(rowText(table, 0)).toBe(
      ['Resource', 'Capacity', 'Allocatable', 'Requested', 'Schedulable', 'In use', 'Free'].join(
        '',
      ),
    );
    expect(rowText(table, 1)).toBe(
      [
        'CPU',
        formatCpu(solo.cpu.capacity),
        formatCpu(solo.cpu.allocatable),
        formatCpu(solo.cpu.requested),
        formatCpu(solo.cpu.schedulable),
        formatCpu(solo.cpu.inUse),
        formatCpu(solo.cpu.free),
      ].join(''),
    );
    expect(rowText(table, 2)).toBe(
      [
        'Memory',
        formatBytes(solo.memory.capacity),
        formatBytes(solo.memory.allocatable),
        formatBytes(solo.memory.requested),
        formatBytes(solo.memory.schedulable),
        formatBytes(solo.memory.inUse),
        formatBytes(solo.memory.free),
      ].join(''),
    );
    expect(rowText(table, 3)).toBe(
      [
        'Disk',
        formatBytes(solo.disk.capacity),
        formatBytes(solo.disk.allocatable),
        formatBytes(solo.disk.requested),
        formatBytes(solo.disk.schedulable),
        formatBytes(solo.disk.inUse),
        formatBytes(solo.disk.free),
      ].join(''),
    );
  });

  test('an unmeasured node shows dashes with its reasons outside the scroll, and a known zero stays zero', () => {
    const unmeasured = topReadOf('top-unmeasured-with-other');
    if (unmeasured.report === null || unmeasured.report.status !== 'report') {
      throw new Error('the fixture carries a node list');
    }
    const report = unmeasured.report.report;
    const solo = report.nodes[0];
    if (solo === undefined) throw new Error('the fixture carries solo-1');
    const cpuMemReason = report.cpuMemAbsent ?? '';
    const diskReason = report.diskAbsent ?? '';
    renderNodes({ topRead: { status: 'ready', value: unmeasured } });
    const table = screen.getByRole('table', { name: 'solo-1' });
    expect(rowText(table, 1)).toBe(
      [
        'CPU',
        formatCpu(solo.cpu.capacity),
        formatCpu(solo.cpu.allocatable),
        formatCpu(solo.cpu.requested),
        formatCpu(solo.cpu.schedulable),
        `—${cpuMemReason}`,
        `—${cpuMemReason}`,
      ].join(''),
    );
    // A known zero stays a zero: the disk's requested 0 B is a fact, not an absence.
    expect(rowText(table, 3)).toContain(formatBytes(0));
    const scroll = table.closest('.data-table-scroll');
    if (scroll === null) throw new Error('the resource table scrolls');
    const notes = cardOf('Resources').querySelectorAll('.resource-bar-reason');
    expect(notes).toHaveLength(2);
    for (const note of notes) {
      expect(scroll.contains(note)).toBe(false);
    }
    const noteText = cardOf('Resources').textContent ?? '';
    expect(noteText).toContain(`CPU and memory: ${cpuMemReason}`);
    expect(noteText).toContain(`Disk: ${diskReason}`);
  });

  test('readiness and cordoning come from the top read directly, with no health, role or uptime inference', () => {
    const cordoned = topReadOf('top-not-ready-cordoned');
    renderNodes({
      topRead: { status: 'ready', value: cordoned },
      cachedStatus: statusReadOf('status-healthy'),
    });
    const status = cardOf('Status');
    expect(within(status).getByText('NotReady · cordoned')).toBeDefined();
    const text = status.textContent ?? '';
    expect(text).not.toContain('Health');
    expect(text).not.toContain('uptime');
    expect(text).not.toContain('role');
    expect(within(status).getByText('Not signalled in cached status')).toBeDefined();
  });

  test('an unavailable cached status reads Unknown with its reason, and the top facts survive', () => {
    const legs: Array<{
      readonly name: string;
      readonly cached: NodesScreenProps['cachedStatus'];
      readonly reason: string;
    }> = [
      {
        name: 'missing',
        cached: null,
        reason: 'no cached status read is available',
      },
      {
        name: 'unreached',
        cached: statusReadOf('status-unreachable'),
        reason: 'the cached status read did not reach the cluster',
      },
      {
        name: 'platform unread',
        cached: statusReadOf('status-platform-forbidden'),
        reason: 'the platform stack was not read in the cached status',
      },
      {
        name: 'no report',
        cached: statusReadOf('status-ctor-failed'),
        reason: 'the cached status read did not reach the cluster',
      },
    ];
    const topRead: NodesScreenProps['topRead'] = {
      status: 'ready',
      value: topReadOf('top-measured-with-other'),
    };
    for (const leg of legs) {
      const { view } = renderNodes({ topRead, cachedStatus: leg.cached });
      const status = cardOf('Status');
      expect(within(status).getByText('Unknown'), leg.name).toBeDefined();
      expect(status.textContent ?? '', leg.name).toContain(leg.reason);
      expect(status.querySelector('.pill'), leg.name).toBeNull();
      // A secondary cached failure never flips the primary: the node facts stay on the page.
      expect(within(cardOf('Machine')).getByText('2 cores'), leg.name).toBeDefined();
      view.unmount();
    }
  });

  test('a valid cached false is a neutral not-signalled with its as-of, and a wrong target stays Unknown', () => {
    const first = renderNodes({
      topRead: { status: 'ready', value: topReadOf('top-measured-with-other') },
      cachedStatus: statusReadOf('status-healthy'),
    });
    const status = cardOf('Status');
    const pill = status.querySelector('.pill');
    expect(pill?.getAttribute('data-tone')).toBe('neutral');
    expect(pill?.textContent).toBe('Not signalled in cached status');
    expect(status.querySelector('.pill[data-tone="ok"]')).toBeNull();
    const text = first.view.container.textContent ?? '';
    expect(text).not.toContain('No pressure');
    expect(text).not.toContain('Healthy');
    expect(
      within(status).getByText(`${new Date(pack.at).toISOString()} · 1 min ago`),
    ).toBeDefined();
    first.view.unmount();

    // The wrong-target guard keys on the local target prop alone — no fixture is rewritten.
    const wrong = renderNodes({
      target: 'fixture-staging',
      topRead: { status: 'ready', value: topReadOf('top-measured-with-other') },
      cachedStatus: statusReadOf('status-healthy'),
    });
    const wrongStatus = cardOf('Status');
    expect(within(wrongStatus).getByText('Unknown')).toBeDefined();
    expect(wrongStatus.textContent ?? '').toContain(
      'the cached status is for fixture-prod, not this target',
    );
    expect(wrongStatus.querySelector('.pill')).toBeNull();
    expect(within(cardOf('Machine')).getByText('2 cores')).toBeDefined();
    wrong.view.unmount();
  });

  test('selection is host-controlled: no automatic callbacks, and a missing choice substitutes nothing', async () => {
    const readyTop: NodesScreenProps['topRead'] = {
      status: 'ready',
      value: topReadOf('top-measured-with-other'),
    };
    const { select, refresh, rerender, view } = renderNodes({
      topRead: readyTop,
      cachedStatus: statusReadOf('status-healthy'),
    });
    // A null selection shows the first node, and no onSelect fires for that choice.
    expect(screen.getByRole('table', { name: 'solo-1' })).toBeDefined();
    expect(screen.getByRole('radio', { name: 'solo-1' }).getAttribute('aria-checked')).toBe('true');
    expect(select).not.toHaveBeenCalled();
    expect(refresh).not.toHaveBeenCalled();

    // An explicit selection absent from the latest list: the chooser stays, nothing substitutes.
    rerender({ selectedNode: 'ghost' });
    expect(
      screen.getByRole('heading', { name: 'The chosen node is not in this read' }),
    ).toBeDefined();
    expect(screen.getByRole('radiogroup', { name: 'Node' })).toBeDefined();
    expect(screen.queryByRole('table', { name: 'solo-1' })).toBeNull();
    expect((view.container.textContent ?? '').includes('Machine type')).toBe(false);
    expect(select).not.toHaveBeenCalled();
    expect(refresh).not.toHaveBeenCalled();

    // The chooser's own user change is the only source of onSelectNode.
    const user = userEvent.setup();
    await user.click(screen.getByRole('radio', { name: 'solo-1' }));
    expect(select).toHaveBeenCalledTimes(1);
    expect(select).toHaveBeenCalledWith('solo-1');

    // The host applies the selection; renders and top changes never refresh or re-select.
    rerender({ selectedNode: 'solo-1' });
    expect(screen.getByRole('table', { name: 'solo-1' })).toBeDefined();
    expect(within(cardOf('Node inspection')).getByText('Not checked yet.')).toBeDefined();
    rerender({ topRead: { status: 'pending' } });
    rerender({ topRead: readyTop });
    expect(select).toHaveBeenCalledTimes(1);
    expect(refresh).not.toHaveBeenCalled();
  });

  test('an empty node list is its own absence, apart from a vanished choice, and invents no substitute', () => {
    const empty: NodesScreenProps['topRead'] = {
      status: 'ready',
      value: topVariantOf('top-measured-with-other', []),
    };
    const first = renderNodes({ topRead: empty });
    expect(screen.getByRole('heading', { name: 'The report’s node list is empty' })).toBeDefined();
    // The empty list is not worded as a vanished choice, and no chooser is invented for it.
    expect(
      screen.queryByRole('heading', { name: 'The chosen node is not in this read' }),
    ).toBeNull();
    expect(screen.queryByRole('radiogroup', { name: 'Node' })).toBeNull();
    expect(first.select).not.toHaveBeenCalled();
    // The target-wide inspection stays below the empty list: it reads the machine, not a node.
    expect(
      within(cardOf('Node inspection')).getByText(
        'Target-wide — the inspection reads the target machine, not one node.',
      ),
    ).toBeDefined();
    first.view.unmount();

    // A chosen node held while the list empties changes the wording not at all: the empty
    // list is what is said, and no other node's facts are switched to.
    const held = renderNodes({ topRead: empty, selectedNode: 'solo-1' });
    expect(screen.getByRole('heading', { name: 'The report’s node list is empty' })).toBeDefined();
    expect(
      screen.queryByRole('heading', { name: 'The chosen node is not in this read' }),
    ).toBeNull();
    expect(held.select).not.toHaveBeenCalled();
    held.view.unmount();
  });

  test('a full completed inspection shows the active verdict, all eight raw fields with their sources, and its checked age', async () => {
    const { select, refresh } = renderNodes({
      topRead: { status: 'ready', value: topReadOf('top-measured-with-other') },
      cachedStatus: statusReadOf('status-healthy'),
      inspection: inspectionOf('node-active-full'),
    });
    const card = cardOf('Node inspection');
    expect(within(card).getByText('Active (4G)')).toBeDefined();
    expect(within(card).getByText('solo-1')).toBeDefined();
    expect(within(card).getByText('2023-11-14T22:13:20.000Z · 1 min ago')).toBeDefined();
    expect(within(card).getByText('v1.35.5+k3s1')).toBeDefined();
    expect(within(card).getByText('false')).toBeDefined();
    expect(within(card).getByText('NoSwap')).toBeDefined();
    expect(within(card).getByText('4294967296')).toBeDefined();
    expect(within(card).getByText('/swapfile file 4G 0B -2')).toBeDefined();
    expect(within(card).getByText('10')).toBeDefined();
    expect(within(card).getByText('2GiB')).toBeDefined();
    expect(within(card).getByText('applied: /swapfile 4G, swappiness 10')).toBeDefined();
    expect(within(card).getAllByText('from the kube API')).toHaveLength(4);
    expect(within(card).getAllByText('over SSH')).toHaveLength(4);
    expect(within(card).queryByText('Unknown')).toBeNull();
    // The associated kubelet fact shows on the selected node's own card, beside the
    // inspection's own receipt time — never the top read's.
    expect(within(cardOf('Kubernetes')).getByText('v1.35.5+k3s1')).toBeDefined();
    expect(
      within(cardOf('Kubernetes')).getByText('2023-11-14T22:13:20.000Z · 1 min ago'),
    ).toBeDefined();
    const user = userEvent.setup();
    await user.click(screen.getByRole('button', { name: 'Refresh' }));
    expect(refresh).toHaveBeenCalledTimes(1);
    expect(select).not.toHaveBeenCalled();
  });

  test('an SSH-unavailable inspection keeps the API’s active verdict and words each missing SSH field', () => {
    renderNodes({
      topRead: { status: 'ready', value: topReadOf('top-measured-with-other') },
      cachedStatus: statusReadOf('status-healthy'),
      inspection: inspectionOf('node-api-active-ssh-unavailable'),
    });
    const card = cardOf('Node inspection');
    // The API verdict stands although SSH could not connect; it is not reclassified.
    expect(within(card).getByText('Active')).toBeDefined();
    expect(within(card).getByText('v1.35.5+k3s1')).toBeDefined();
    expect(within(card).getAllByText('Unknown')).toHaveLength(4);
    const reason =
      'over SSH — ssh could not reach the node — ssh: connect to host solo-1 port 22: Connection refused';
    expect(within(card).getAllByText(reason)).toHaveLength(4);
    expect(within(card).getByText('The SSH facts are incomplete in this result.')).toBeDefined();
    expect(
      within(card).getByText(
        'The SSH group could not be read — ssh could not reach the node — ssh: connect to host solo-1 port 22: Connection refused',
      ),
    ).toBeDefined();
    expect(within(card).queryByText('No value reported')).toBeNull();
    expect(within(cardOf('Kubernetes')).getByText('v1.35.5+k3s1')).toBeDefined();
  });

  test('an API-unavailable inspection keeps the SSH facts and words the API absence', () => {
    renderNodes({
      topRead: { status: 'ready', value: topReadOf('top-measured-with-other') },
      cachedStatus: statusReadOf('status-healthy'),
      inspection: inspectionOf('node-kube-unavailable-ssh-active'),
    });
    const card = cardOf('Node inspection');
    expect(within(card).getByText('Active (4G)')).toBeDefined();
    expect(within(card).getAllByText('Unknown')).toHaveLength(4);
    const reason =
      'from the kube API — the kube API was not reached — no kubeconfig is cached on this computer';
    expect(within(card).getAllByText(reason)).toHaveLength(4);
    expect(
      within(card).getByText(
        'The kube API group could not be read — the kube API was not reached — no kubeconfig is cached on this computer',
      ),
    ).toBeDefined();
    expect(within(card).getByText('/swapfile file 4G 0B -2')).toBeDefined();
    expect(within(card).getByText('10')).toBeDefined();
    expect(within(card).getByText('2GiB')).toBeDefined();
    expect(within(card).getByText('applied: /swapfile 4G, swappiness 10')).toBeDefined();
    expect(within(card).queryByText('The SSH facts are incomplete in this result.')).toBeNull();
    expect(within(card).queryByText('The kubelet config was not read')).toBeNull();
    expect(within(cardOf('Kubernetes')).getByText('Unknown')).toBeDefined();
    expect(within(cardOf('Kubernetes')).getByText(reason)).toBeDefined();
  });

  test('a no-address inspection is an honest absence, and the primary top facts are unaffected', () => {
    renderNodes({
      topRead: { status: 'ready', value: topReadOf('top-measured-with-other') },
      cachedStatus: statusReadOf('status-healthy'),
      inspection: inspectionOf('node-no-address'),
    });
    const card = cardOf('Node inspection');
    expect(
      within(card).getByText('No public address for server 7 — nothing was inspected.'),
    ).toBeDefined();
    expect(within(card).queryByText('Node name (reported)')).toBeNull();
    expect(within(card).queryByText('Swap provision')).toBeNull();
    expect(within(card).queryByText('v1.35.5+k3s1')).toBeNull();
    expect(within(card).queryByText('Active')).toBeNull();
    expect(within(cardOf('Kubernetes')).getByText('Unknown')).toBeDefined();
    expect(
      within(cardOf('Kubernetes')).getByText('the last inspection read no node report'),
    ).toBeDefined();
    // The primary read's own facts are untouched by the inspection's absence.
    expect(within(cardOf('Machine')).getByText('2 cores')).toBeDefined();
    expect(within(cardOf('Status')).getByText('Ready')).toBeDefined();
  });

  test('an idle inspection says not checked yet and starts nothing', async () => {
    const { select, refresh } = renderNodes({
      topRead: { status: 'ready', value: topReadOf('top-measured-with-other') },
      cachedStatus: statusReadOf('status-healthy'),
    });
    expect(within(cardOf('Node inspection')).getByText('Not checked yet.')).toBeDefined();
    expect(select).not.toHaveBeenCalled();
    expect(refresh).not.toHaveBeenCalled();
    const user = userEvent.setup();
    await user.click(screen.getByRole('button', { name: 'Refresh' }));
    expect(refresh).toHaveBeenCalledTimes(1);
    expect(select).not.toHaveBeenCalled();
  });

  test('a starting inspection with no completed result says so honestly and disables Refresh', () => {
    // The start is in flight and no OpId has been answered: the idle phase carries the local
    // `starting` marker instead of a fabricated id, and no "not checked" headline hides it.
    const { refresh } = renderNodes({
      topRead: { status: 'ready', value: topReadOf('top-measured-with-other') },
      cachedStatus: statusReadOf('status-healthy'),
      inspection: { target: pack.target, phase: { kind: 'idle' }, lastCompleted: null },
      inspectionStarting: true,
    });
    const card = cardOf('Node inspection');
    expect(within(card).getByText('Starting inspection…')).toBeDefined();
    expect(within(card).queryByText('Not checked yet.')).toBeNull();
    const button = within(card).getByRole('button', { name: 'Refresh' });
    expect((button as HTMLButtonElement).disabled).toBe(true);
    expect(refresh).not.toHaveBeenCalled();
  });

  test('a starting inspection keeps the previous completed result and its original age', () => {
    // A refresh whose start is still unanswered keeps the retained result with its own receipt
    // time: no false "not checked", no rewritten age, and Refresh stays disabled while it waits.
    const at = pack.at;
    const { refresh } = renderNodes({
      topRead: { status: 'ready', value: topReadOf('top-measured-with-other') },
      cachedStatus: statusReadOf('status-healthy'),
      inspection: {
        target: pack.target,
        phase: { kind: 'idle' },
        lastCompleted: { at, outcome: completedOutcome(nodeOutcomeOf('node-active-full')) },
      },
      inspectionStarting: true,
    });
    const card = cardOf('Node inspection');
    expect(within(card).getByText('Starting inspection…')).toBeDefined();
    expect(within(card).getByText('Previous result')).toBeDefined();
    expect(card.textContent ?? '').toContain(new Date(at).toISOString());
    expect(within(card).getByRole('button', { name: 'Refresh' })).toHaveProperty('disabled', true);
    expect(refresh).not.toHaveBeenCalled();
  });

  test('a running inspection shows its local stage and progress, disables refresh, and labels a previous result', () => {
    const topRead: NodesScreenProps['topRead'] = {
      status: 'ready',
      value: topReadOf('top-measured-with-other'),
    };
    const withPrevious = renderNodes({
      topRead,
      cachedStatus: statusReadOf('status-healthy'),
      inspection: {
        target: pack.target,
        phase: {
          kind: 'running',
          id: 33,
          stage: { index: 2, total: 4, title: 'Reading swap over SSH' },
          progress: { done: 1, total: 2, unit: 'checks' },
        },
        lastCompleted: {
          at: pack.at,
          outcome: completedOutcome(nodeOutcomeOf('node-active-full')),
        },
      },
    });
    const card = cardOf('Node inspection');
    expect(within(card).getByText('33')).toBeDefined();
    expect(within(card).getByText('2/4')).toBeDefined();
    expect(within(card).getByText('Reading swap over SSH')).toBeDefined();
    expect(within(card).getByText('1/2 checks')).toBeDefined();
    expect(within(card).getByText('Previous result')).toBeDefined();
    expect(within(card).getByText('2023-11-14T22:13:20.000Z · 1 min ago')).toBeDefined();
    expect(within(card).getByText('Active (4G)')).toBeDefined();
    expect(screen.getByRole('button', { name: 'Refresh' }).hasAttribute('disabled')).toBe(true);
    withPrevious.view.unmount();

    const withoutPrevious = renderNodes({
      topRead,
      cachedStatus: statusReadOf('status-healthy'),
      inspection: {
        target: pack.target,
        phase: {
          kind: 'running',
          id: 34,
          stage: null,
          progress: { done: 7, total: null, unit: 'files' },
        },
        lastCompleted: null,
      },
    });
    const runningCard = cardOf('Node inspection');
    expect(within(runningCard).getByText('34')).toBeDefined();
    expect(within(runningCard).getByText('7 files')).toBeDefined();
    expect(within(runningCard).queryByText('Stage')).toBeNull();
    expect(within(runningCard).queryByText('Previous result')).toBeNull();
    expect(screen.getByRole('button', { name: 'Refresh' }).hasAttribute('disabled')).toBe(true);
    withoutPrevious.view.unmount();
  });

  test('a failed inspection shows the source error and keeps the previous result when supplied', () => {
    const failed = topReadOf('top-unreachable');
    if (failed.reach.status !== 'unreachable') throw new Error('the fixture’s read is unreachable');
    const topRead: NodesScreenProps['topRead'] = {
      status: 'ready',
      value: topReadOf('top-measured-with-other'),
    };
    const withPrevious = renderNodes({
      topRead,
      cachedStatus: statusReadOf('status-healthy'),
      inspection: {
        target: pack.target,
        phase: { kind: 'failed', id: 35, error: failed.reach.error },
        lastCompleted: {
          at: pack.at,
          outcome: completedOutcome(nodeOutcomeOf('node-active-full')),
        },
      },
    });
    const card = cardOf('Node inspection');
    expect(
      within(card).getByText(
        'The inspection failed — the cluster API request failed (unreachable): no answer within 12 s',
      ),
    ).toBeDefined();
    expect(within(card).getByText('35')).toBeDefined();
    expect(within(card).getByText('Previous result')).toBeDefined();
    expect(within(card).getByText('Active (4G)')).toBeDefined();
    withPrevious.view.unmount();

    const withoutPrevious = renderNodes({
      topRead,
      cachedStatus: statusReadOf('status-healthy'),
      inspection: {
        target: pack.target,
        phase: { kind: 'failed', id: null, error: pack.fence },
        lastCompleted: null,
      },
    });
    const bare = cardOf('Node inspection');
    expect(
      within(bare).getByText(
        'The inspection failed — This development build reads clusters only of a store inside APPRAFTER_SANDBOX.',
      ),
    ).toBeDefined();
    expect(within(bare).queryByText('Operation')).toBeNull();
    expect(within(bare).queryByText('Previous result')).toBeNull();
    withoutPrevious.view.unmount();
  });

  test('a cancelled inspection keeps the previous result, and a foreign target hides its operation and result', async () => {
    const topRead: NodesScreenProps['topRead'] = {
      status: 'ready',
      value: topReadOf('top-measured-with-other'),
    };
    const { refresh, rerender } = renderNodes({
      topRead,
      cachedStatus: statusReadOf('status-healthy'),
      inspection: {
        target: pack.target,
        phase: { kind: 'cancelled', id: 36 },
        lastCompleted: {
          at: pack.at,
          outcome: completedOutcome(nodeOutcomeOf('node-active-full')),
        },
      },
    });
    const card = cardOf('Node inspection');
    expect(within(card).getByText('The inspection was cancelled.')).toBeDefined();
    expect(within(card).getByText('36')).toBeDefined();
    expect(within(card).getByText('Previous result')).toBeDefined();
    expect(within(card).getByText('Active (4G)')).toBeDefined();
    expect(within(cardOf('Kubernetes')).getByText('v1.35.5+k3s1')).toBeDefined();

    // The host retargets the same inspection snapshot: its operation and result hide here.
    rerender({
      inspection: {
        ...inspectionOf('node-active-full'),
        target: 'fixture-staging',
        phase: { kind: 'cancelled', id: 36 },
      },
    });
    const foreign = cardOf('Node inspection');
    expect(
      within(foreign).getByText(
        'This inspection belongs to a different target, so its operation and result are hidden here.',
      ),
    ).toBeDefined();
    const text = foreign.textContent ?? '';
    expect(text).not.toContain('36');
    expect(text).not.toContain('Active (4G)');
    expect(text).not.toContain('v1.35.5+k3s1');
    expect(text).not.toContain('Previous result');
    expect(within(cardOf('Kubernetes')).getByText('Unknown')).toBeDefined();
    // Refresh stays available for the current target and calls only its own callback.
    const user = userEvent.setup();
    await user.click(screen.getByRole('button', { name: 'Refresh' }));
    expect(refresh).toHaveBeenCalledTimes(1);
  });

  test('ages follow the supplied clock, the header slot is opt-in, and renders never touch the pack', async () => {
    const before = JSON.stringify(pack);
    const topRead: NodesScreenProps['topRead'] = {
      status: 'ready',
      value: topReadOf('top-measured-with-other'),
    };
    const live = mock();
    const { refresh, select, rerender, view } = renderNodes({
      topRead,
      cachedStatus: statusReadOf('status-healthy'),
      inspection: inspectionOf('node-active-full'),
    });
    expect(
      within(cardOf('Node inspection')).getByText('2023-11-14T22:13:20.000Z · 1 min ago'),
    ).toBeDefined();
    expect(view.container.querySelector('.page-actions')).toBeNull();
    rerender({
      now: LATER,
      liveControl: (
        <button type="button" onClick={live}>
          Own control
        </button>
      ),
    });
    expect(
      within(cardOf('Node inspection')).getByText('2023-11-14T22:13:20.000Z · 2 d ago'),
    ).toBeDefined();
    expect(within(cardOf('Status')).getByText(/2 d ago/)).toBeDefined();
    expect(view.container.querySelector('.page-actions')).not.toBeNull();
    const user = userEvent.setup();
    await user.click(screen.getByRole('button', { name: 'Own control' }));
    expect(live).toHaveBeenCalledTimes(1);
    await user.click(screen.getByRole('button', { name: 'Refresh' }));
    expect(refresh).toHaveBeenCalledTimes(1);
    // No prep action is invented: the inspection is shown, never instructed.
    expect((view.container.textContent ?? '').match(/prep/i)).toBeNull();
    expect(select).not.toHaveBeenCalled();
    view.unmount();
    renderNodes({ topRead: { status: 'pending' } }).view.unmount();
    renderNodes({ topRead: { status: 'error', error: pack.fence } }).view.unmount();
    renderNodes({
      topRead: { status: 'ready', value: topReadOf('top-no-nodes') },
      selectedNode: 'ghost',
    }).view.unmount();
    expect(JSON.stringify(pack)).toBe(before);
  });

  test('all four node fixture ids are covered, and representative renders leave the pack unchanged', () => {
    // List exhaustion: the test's own id set is the pack's whole node map.
    const sortedNodeIds: Array<string> = [...NODE_IDS].sort();
    expect(sortedNodeIds).toEqual(Object.keys(pack.node).sort());
    const topRead: NodesScreenProps['topRead'] = {
      status: 'ready',
      value: topReadOf('top-measured-with-other'),
    };
    for (const id of NODE_IDS) {
      const { view } = renderNodes({
        topRead,
        cachedStatus: statusReadOf('status-healthy'),
        inspection: inspectionOf(id),
      });
      expect(view.container.querySelector('.card'), id).not.toBeNull();
      const text = view.container.textContent ?? '';
      if (id === 'node-no-address') {
        expect(text, id).toContain('No public address for server 7');
      } else {
        expect(text, id).toContain('Active');
      }
      view.unmount();
    }
    const before = JSON.stringify(pack);
    renderNodes({ topRead: { status: 'pending' } }).view.unmount();
    renderNodes({ topRead: { status: 'error', error: pack.fence } }).view.unmount();
    renderNodes({
      topRead: { status: 'ready', value: topReadOf('top-unreachable') },
    }).view.unmount();
    renderNodes({
      topRead: { status: 'ready', value: topReadOf('top-no-node-list') },
    }).view.unmount();
    renderNodes({
      topRead,
      cachedStatus: statusReadOf('status-unreachable'),
      inspection: inspectionOf('node-no-address'),
      selectedNode: 'ghost',
    }).view.unmount();
    renderNodes({
      topRead,
      cachedStatus: statusReadOf('status-healthy'),
      inspection: inspectionOf('node-kube-unavailable-ssh-active'),
    }).view.unmount();
    expect(JSON.stringify(pack)).toBe(before);
  });

  test('the D5 cached disk-pressure status signals through its own object and its own age', () => {
    // Catalog exhaustion: the D5 status map carries exactly the one measured-pressure read.
    expect([...Object.keys(D5.status)].sort()).toEqual(['status-disk-pressure']);
    const cached = d5StatusReadOf('status-disk-pressure');
    if (cached.reach.status !== 'reached' || cached.report === null) {
      throw new Error('the D5 status fixture reached its cluster with a report');
    }
    expect(cached.report.summary.nodeDiskPressure).toBe(true);
    const { select, refresh, view } = renderNodes({
      topRead: { status: 'ready', value: topReadOf('top-measured-with-other') },
      cachedStatus: cached,
      inspection: inspectionOf('node-active-full'),
    });
    const status = cardOf('Status');
    const pill = status.querySelector('.pill');
    expect(pill?.getAttribute('data-tone')).toBe('warn');
    expect(pill?.textContent).toBe('Signalled in cached status');
    expect(status.querySelector('.pill[data-tone="ok"]')).toBeNull();
    // The age is the pack's own receipt time against the supplied clock, never a poll oracle.
    expect(rowValueOf(status, 'Cached status as of')).toBe(
      `${new Date(D5.at).toISOString()} · 1 min ago`,
    );
    expect(
      (status.textContent ?? '').includes(
        'Target-level signal from the cached status read, not a per-node measurement.',
      ),
    ).toBe(true);
    // A pure render starts no polling: nothing was selected or refreshed.
    expect(select).not.toHaveBeenCalled();
    expect(refresh).not.toHaveBeenCalled();
    expect(view.container.querySelector('.card')).not.toBeNull();
  });

  test('the D5 inspection that reported another node stays guarded, and no read is rewritten to force a match', () => {
    const outcome = d5CompletedOutcomeOf('node-name-other');
    if (outcome.result.status !== 'read') throw new Error('the D5 fixture read the node');
    // The genuine report carries solo-2: it is used as-is, never rewritten to fit solo-1.
    expect(outcome.result.report.swap.nodeName).toBe('solo-2');
    const { select, refresh, view } = renderNodes({
      topRead: { status: 'ready', value: topReadOf('top-measured-with-other') },
      cachedStatus: statusReadOf('status-healthy'),
      inspection: d5InspectionOf('node-name-other'),
      selectedNode: 'solo-1',
    });
    const kubernetes = cardOf('Kubernetes');
    expect(rowValueOf(kubernetes, 'Kubelet version')).toBe('Unknown');
    expect((kubernetes.textContent ?? '').includes('the last inspection reported solo-2')).toBe(
      true,
    );
    // The mismatched inspection's own value never leaks into the selected node's card.
    expect((kubernetes.textContent ?? '').includes('v1.35.5+k3s1')).toBe(false);
    // The inspection keeps its own receipt time beside the guarded fact.
    expect(rowValueOf(kubernetes, 'Target inspection checked')).toBe(
      `${new Date(pack.at).toISOString()} · 1 min ago`,
    );
    expect(select).not.toHaveBeenCalled();
    expect(refresh).not.toHaveBeenCalled();
    expect(view.container.querySelector('.card')).not.toBeNull();
  });

  test('the D5 source refusals stay independent: a config miss dims only its two fields, an API ban only the API four', () => {
    const topRead: NodesScreenProps['topRead'] = {
      status: 'ready',
      value: topReadOf('top-measured-with-other'),
    };
    const configDetail =
      'Error from server (InternalError): an error on the server ("") has prevented the request from succeeding';
    const config = renderNodes({
      topRead,
      cachedStatus: statusReadOf('status-healthy'),
      inspection: d5InspectionOf('node-config-unread'),
    });
    let card = cardOf('Node inspection');
    // The kube API's own fields keep their values; only the two config-sourced fields dim.
    expect(rowValueOf(card, 'kubeletVersion')).toBe('v1.35.5+k3s1');
    expect(rowValueOf(card, 'swapCapacity')).toBe('4294967296');
    expect(rowValueOf(card, 'failSwapOn')).toBe('Unknown');
    expect(rowValueOf(card, 'swapBehavior')).toBe('Unknown');
    expect(
      within(card).getAllByText(
        `from the kube API — the kubelet config was not read — ${configDetail}`,
      ),
    ).toHaveLength(2);
    expect(within(card).getAllByText('from the kube API')).toHaveLength(2);
    expect(
      within(card).getByText(`The kubelet config was not read — ${configDetail}`),
    ).toBeDefined();
    expect(within(card).queryByText(/The kube API group could not be read/)).toBeNull();
    expect(within(card).queryByText(/The SSH group could not be read/)).toBeNull();
    expect(within(card).getByText('Active (4G)')).toBeDefined();
    config.view.unmount();

    const forbiddenDetail = 'Error from server (Forbidden): nodes is forbidden';
    const forbidden = renderNodes({
      topRead,
      cachedStatus: statusReadOf('status-healthy'),
      inspection: d5InspectionOf('node-api-forbidden-ssh-active'),
    });
    card = cardOf('Node inspection');
    // The SSH side survives the API refusal: its four facts stay on the page, never hidden.
    expect(within(card).getByText('/swapfile file 4G 0B -2')).toBeDefined();
    expect(within(card).getByText('10')).toBeDefined();
    expect(within(card).getByText('2GiB')).toBeDefined();
    expect(
      within(card).getAllByText(`from the kube API — the kube API refused — ${forbiddenDetail}`),
    ).toHaveLength(4);
    expect(
      within(card).getByText(
        `The kube API group could not be read — the kube API refused — ${forbiddenDetail}`,
      ),
    ).toBeDefined();
    expect(within(card).queryByText(/The SSH group could not be read/)).toBeNull();
    expect(within(card).queryByText('The SSH facts are incomplete in this result.')).toBeNull();
    expect(within(card).getByText('Active (4G)')).toBeDefined();
    forbidden.view.unmount();
  });

  test('every D5 SSH refusal shows its own words beside the surviving API verdict and values', () => {
    const allNodeIds = Object.keys(D5.node);
    expect(allNodeIds).toHaveLength(18);
    const SSH_IDS = [
      'node-ssh-failed',
      'node-ssh-host-key-changed',
      'node-ssh-host-unknown',
      'node-ssh-key-missing',
      'node-ssh-key-needs-passphrase',
      'node-ssh-key-refused',
      'node-ssh-no-answer',
      'node-ssh-tool-missing',
      'node-ssh-unreachable',
    ] as const;
    // Family exhaustion: the ssh prefix covers exactly these nine of the eighteen outcomes;
    // with the one D5 status and the three D5 top reads, all 22 matrix cases are covered.
    const sortedSshIds: Array<string> = [...SSH_IDS].sort();
    expect(sortedSshIds).toEqual(allNodeIds.filter((id) => id.startsWith('node-ssh-')).sort());
    const words: Record<(typeof SSH_IDS)[number], string> = {
      'node-ssh-failed': 'ssh failed (exit 255): ssh: exchanged no banner',
      'node-ssh-host-key-changed': 'the SSH host key changed',
      'node-ssh-host-unknown': 'the SSH host is not known',
      'node-ssh-key-missing': 'the SSH key at /home/fixture/.ssh/id_ed25519 is missing',
      'node-ssh-key-needs-passphrase':
        'the SSH key at /home/fixture/.ssh/id_ed25519 needs a passphrase',
      'node-ssh-key-refused': 'the SSH key was refused',
      'node-ssh-no-answer': 'ssh received no answer within 12 s',
      'node-ssh-tool-missing': 'ssh is unavailable — no ssh on the tool path',
      'node-ssh-unreachable':
        'ssh could not reach the node — ssh: connect to host solo-1 port 22: Connection refused',
    };
    const topRead: NodesScreenProps['topRead'] = {
      status: 'ready',
      value: topReadOf('top-measured-with-other'),
    };
    for (const id of SSH_IDS) {
      const { view } = renderNodes({
        topRead,
        cachedStatus: statusReadOf('status-healthy'),
        inspection: d5InspectionOf(id),
      });
      const card = cardOf('Node inspection');
      // Core's own verdict and the API four are never reclassified by an SSH refusal.
      expect(within(card).getByText('Active'), id).toBeDefined();
      expect(within(card).getByText('v1.35.5+k3s1'), id).toBeDefined();
      expect(within(card).getByText('NoSwap'), id).toBeDefined();
      expect(within(card).getByText('4294967296'), id).toBeDefined();
      const refusal = words[id];
      expect(within(card).getAllByText(`over SSH — ${refusal}`), id).toHaveLength(4);
      expect(
        within(card).getByText(`The SSH group could not be read — ${refusal}`),
        id,
      ).toBeDefined();
      expect(
        within(card).getByText('The SSH facts are incomplete in this result.'),
        id,
      ).toBeDefined();
      // Each refused SSH field reads Unknown with the refusal's own words, never a blank or zero.
      expect(rowValueOf(card, 'swapon'), id).toBe('Unknown');
      view.unmount();
    }
  });

  test('the remediable SSH refusals word the desktop-versus-CLI difference, the others invent no remedy', () => {
    // WI-972: CLI success and desktop refusal can coexist by policy — the desktop's ssh reads
    // no SSH configuration, uses no agent, offers one identity file and records no host key,
    // while the CLI's may. WI-974: that one file is the target's own pair's private half when
    // the target names a key, else Desktop's default — the remedies say which. They also name
    // the terminal CLI read as the owner's verification, and never advise removing a key's
    // encryption or relaxing host keys.
    const REMEDY_IDS = [
      'node-ssh-key-missing',
      'node-ssh-key-needs-passphrase',
      'node-ssh-key-refused',
      'node-ssh-host-unknown',
    ] as const;
    const fragments: Record<(typeof REMEDY_IDS)[number], readonly string[]> = {
      'node-ssh-key-missing': [
        '/home/fixture/.ssh/id_ed25519',
        'the private half of the target',
        'no ~/.ssh/config',
        'no agent',
        'apprafter node status',
      ],
      'node-ssh-key-needs-passphrase': [
        'encrypted',
        'passphrase',
        'no agent',
        '~/.ssh/config',
        'apprafter node status',
      ],
      'node-ssh-key-refused': [
        'the target’s configured SSH key',
        'no ~/.ssh/config',
        'no agent',
        'apprafter node status',
      ],
      'node-ssh-host-unknown': ['already recorded', 'never records one', 'apprafter node status'],
    };
    const NO_REMEDY_IDS = [
      'node-ssh-failed',
      'node-ssh-host-key-changed',
      'node-ssh-no-answer',
      'node-ssh-tool-missing',
      'node-ssh-unreachable',
    ] as const;
    const topRead: NodesScreenProps['topRead'] = {
      status: 'ready',
      value: topReadOf('top-measured-with-other'),
    };
    for (const id of REMEDY_IDS) {
      const { view } = renderNodes({
        topRead,
        cachedStatus: statusReadOf('status-healthy'),
        inspection: d5InspectionOf(id),
      });
      const card = cardOf('Node inspection');
      const notes = Array.from(card.querySelectorAll('.nodes-note')).map(
        (note) => note.textContent ?? '',
      );
      const remedy = notes.find(
        (text) => text.includes('Desktop') && text.includes('apprafter node status'),
      );
      expect(remedy, id).toBeDefined();
      for (const fragment of fragments[id]) {
        expect(remedy?.includes(fragment), `${id}: ${fragment}`).toBe(true);
      }
      // No remedy weakens the boundary: no stripping a key's encryption, no host-key relaxation.
      expect(/without a passphrase|unencrypt|decrypt/i.test(remedy ?? ''), id).toBe(false);
      expect(/accept-new|StrictHostKeyChecking/i.test(remedy ?? ''), id).toBe(false);
      // The partial API facts stay beside the remedy: Core's verdict and values render unchanged.
      expect(within(card).getByText('Active'), id).toBeDefined();
      expect(within(card).getByText('v1.35.5+k3s1'), id).toBeDefined();
      view.unmount();
    }
    for (const id of NO_REMEDY_IDS) {
      const { view } = renderNodes({
        topRead,
        cachedStatus: statusReadOf('status-healthy'),
        inspection: d5InspectionOf(id),
      });
      const card = cardOf('Node inspection');
      expect(within(card).queryByText(/apprafter node status/), id).toBeNull();
      view.unmount();
    }
  });

  test('every D5 non-active swap state shows Core’s own verdict and detail, and the pack is untouched', () => {
    const allNodeIds = Object.keys(D5.node);
    const SWAP_IDS = [
      'node-swap-eligible-not-applied',
      'node-swap-ineligible',
      'node-swap-orphan',
      'node-swap-provision-failed',
      'node-swap-skipped-by-env',
      'node-swap-unknown',
    ] as const;
    // Family exhaustion: the swap prefix covers exactly these six; with the nine ssh and the
    // three named refusals above, all eighteen D5 node outcomes are covered.
    const sortedSwapIds: Array<string> = [...SWAP_IDS].sort();
    expect(sortedSwapIds).toEqual(allNodeIds.filter((id) => id.startsWith('node-swap-')).sort());
    const verdicts: Array<{
      readonly id: (typeof SWAP_IDS)[number];
      readonly verdict: string;
      readonly detail: string | null;
    }> = [
      { id: 'node-swap-eligible-not-applied', verdict: 'Eligible, not applied', detail: null },
      { id: 'node-swap-ineligible', verdict: 'Ineligible', detail: 'k8s <1.34' },
      { id: 'node-swap-orphan', verdict: 'Orphan swapfile', detail: null },
      { id: 'node-swap-provision-failed', verdict: 'Provision failed', detail: 'mkswap exited 1' },
      { id: 'node-swap-skipped-by-env', verdict: 'Skipped by environment', detail: null },
      { id: 'node-swap-unknown', verdict: 'Unknown', detail: null },
    ];
    const before = JSON.stringify(D5);
    const topRead: NodesScreenProps['topRead'] = {
      status: 'ready',
      value: topReadOf('top-measured-with-other'),
    };
    for (const id of SWAP_IDS) {
      const { view } = renderNodes({
        topRead,
        cachedStatus: statusReadOf('status-healthy'),
        inspection: d5InspectionOf(id),
      });
      const card = cardOf('Node inspection');
      const expected = verdicts.find((entry) => entry.id === id);
      if (expected === undefined) throw new Error(`${id} has an expected verdict`);
      expect(rowValueOf(card, 'Swap provision'), id).toBe(expected.verdict);
      if (expected.detail === null) {
        expect(within(card).queryByText('Detail'), id).toBeNull();
      } else {
        expect(rowValueOf(card, 'Detail'), id).toBe(expected.detail);
      }
      expect(rowValueOf(card, 'Node name (reported)'), id).toBe(
        id === 'node-swap-unknown' ? 'Unknown' : 'solo-1',
      );
      if (id === 'node-swap-provision-failed') {
        // The failed breadcrumb is Core's own raw report, shown as-is.
        expect(rowValueOf(card, 'provisionBreadcrumb'), id).toBe('failed: mkswap exited 1');
      }
      view.unmount();
    }
    expect(JSON.stringify(D5)).toBe(before);
  });

  test('the genuine configuration machine type renders the same cx22 in the Machine card', () => {
    // The reach pack's one server-type projection, passed as the pure machineSku prop:
    // a scalar configuration fact, not a report field and not a native summary.
    const before = JSON.stringify(D5_REACH_FIXTURES);
    const sku = D5_REACH_FIXTURES.serverType['target-show-server-type'];
    expect(sku).toBe('cx22');
    const { rerender } = renderNodes({
      topRead: { status: 'ready', value: topReadOf('top-measured-with-other') },
      cachedStatus: statusReadOf('status-healthy'),
    });
    // The existing null case is retained: without the prop the row stays Unknown.
    expect(rowValueOf(cardOf('Machine'), 'Machine type')).toBe('Unknown');
    rerender({ machineSku: sku });
    // The Machine card's own type row carries the sku exactly, beside the read's facts.
    expect(rowValueOf(cardOf('Machine'), 'Machine type')).toBe('cx22');
    expect(within(cardOf('Machine')).getByText('2 cores')).toBeDefined();
    expect(JSON.stringify(D5_REACH_FIXTURES)).toBe(before);
  });
});
