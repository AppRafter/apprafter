// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Nodes page (WI-673) against the generated H1 fixture pack only: the named top and
// status fixtures narrow through their own LiveRead guards, the four node outcomes stay the
// pack's own completed `Outcome<NodeStatus>` values (a guard narrows, nothing is rebuilt),
// and every id list is asserted equal to Object.keys of its pack map, so a future fixture
// addition can never silently drop coverage. No envelope, report, error or outcome object is
// ever built here — the only literals are the screen's local UI phase metadata, the spies and
// machineSku:null. The clock is a fixed offset from the pack's own receipt time, never wall
// time, and no test starts, subscribes to or cancels any operation.
import { describe, expect, mock, test } from 'bun:test';
import { render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import type { ReactNode } from 'react';
import { formatBytes, formatCpu } from '../../components/resourceQuantity';
import { H1_SCREEN_FIXTURES } from '../../ipc/generated/fixtures/h1-screens';
import type { NodeStatus } from '../../ipc/generated/NodeStatus';
import type { Outcome } from '../../ipc/generated/Outcome';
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
});
