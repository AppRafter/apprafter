// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Core-fixture pack's selectors, checked against the pack itself: the case ids, the fixed
// receipt epoch, clone independence and the honest absences are read straight from the generated
// data, never re-derived in TypeScript. Type witnesses and the cold negative probes are
// compile-only: the project's own `tsc --noEmit` (in `bun run lint`) proves them; Bun's run does
// not, and no probe is ever invoked.
import { expect, test } from 'bun:test';
import { D5_MATRIX_FIXTURES } from '../generated/fixtures/d5-matrix';
import { D5_FIXTURES } from '../generated/fixtures/d5-reports';
import packJson from '../generated/fixtures/d5-reports.json';
import { H1_SCREEN_FIXTURES } from '../generated/fixtures/h1-screens';
import type { LiveRead } from '../generated/LiveRead';
import type { NodeStatus } from '../generated/NodeStatus';
import type { Outcome } from '../generated/Outcome';
import type { PlatformReport } from '../generated/PlatformReport';
import type { StatusReport } from '../generated/StatusReport';
import type { TopRead } from '../generated/TopRead';
import type {
  NodeFixtureId,
  PlatformFixtureId,
  StatusFixtureId,
  TopFixtureId,
} from './d5-fixtures';
import { nodeOutcome, platformFixture, statusFixture, topFixture } from './d5-fixtures';

// Test oracles: the ids the BASE pack is generated with. Production selectors derive theirs
// from the pack itself (plus WI-966's two narrow drilldown ids, witnessed below); this list
// only proves the sets are exact (a wrong member fails `tsc --noEmit`).
const statusIds: readonly (keyof typeof D5_FIXTURES.status)[] = [
  'status-backups-failing',
  'status-healthy',
  'status-platform-forbidden',
  'status-unreachable',
  'status-upgrade-available',
];
const topIds: readonly (keyof typeof D5_FIXTURES.top)[] = [
  'top-measured-with-other',
  'top-no-node-list',
  'top-no-nodes',
  'top-store-refused',
  'top-unmeasured-with-other',
];
const platformIds: readonly PlatformFixtureId[] = ['platform-no-stack', 'platform-stack'];
const nodeIds: readonly NodeFixtureId[] = [
  'node-active-full',
  'node-api-active-ssh-unavailable',
  'node-kube-unavailable-ssh-active',
  'node-no-address',
];

test('the pack has exactly the sixteen generated cases: five status, five top, two platform, four node', () => {
  expect(Object.keys(D5_FIXTURES.status)).toHaveLength(5);
  expect(Object.keys(D5_FIXTURES.top)).toHaveLength(5);
  expect(Object.keys(D5_FIXTURES.platform)).toHaveLength(2);
  expect(Object.keys(D5_FIXTURES.node)).toHaveLength(4);
  expect(Object.keys(D5_FIXTURES.status).sort()).toEqual([...statusIds].sort());
  expect(Object.keys(D5_FIXTURES.top).sort()).toEqual([...topIds].sort());
  expect(Object.keys(D5_FIXTURES.platform).sort()).toEqual([...platformIds].sort());
  expect(Object.keys(D5_FIXTURES.node).sort()).toEqual([...nodeIds].sort());
});

test("every read envelope's receipt is the pack's fixed epoch 1700000000000", () => {
  expect(D5_FIXTURES.at).toBe(1700000000000);
  const envelopes: (LiveRead<StatusReport> | LiveRead<TopRead> | LiveRead<PlatformReport>)[] = [
    ...Object.values(D5_FIXTURES.status),
    ...Object.values(D5_FIXTURES.top),
    ...Object.values(D5_FIXTURES.platform),
  ];
  expect(envelopes).toHaveLength(12);
  for (const read of envelopes) expect(read.at, 'the receipt epoch').toBe(1700000000000);
});

test('each selector answers its own generated case, in all four families', () => {
  for (const id of statusIds) expect(statusFixture(id)).toEqual(D5_FIXTURES.status[id]);
  for (const id of topIds) expect(topFixture(id)).toEqual(D5_FIXTURES.top[id]);
  for (const id of platformIds) expect(platformFixture(id)).toEqual(D5_FIXTURES.platform[id]);
  for (const id of nodeIds) expect(nodeOutcome(id)).toEqual(D5_FIXTURES.node[id]);
});

test('the two WI-966 drilldown ids answer their own generated packs, untouched', () => {
  expect(statusFixture('status-approvals-pending')).toEqual(
    H1_SCREEN_FIXTURES.status['status-approvals-pending'],
  );
  expect(topFixture('top-multi-node-second-unmeasured')).toEqual(
    D5_MATRIX_FIXTURES.top['top-multi-node-second-unmeasured'],
  );
});

test('selectors hand out independent clones: deep-mutating a clone leaves the pack byte-identical', () => {
  const packBefore = JSON.stringify(D5_FIXTURES);
  const first = statusFixture('status-healthy');
  const second = statusFixture('status-healthy');
  expect(first).not.toBe(second);
  expect(first.report).not.toBe(second.report);
  if (first.report === null) throw new Error('status-healthy answers a report');
  first.report.summary.health = 'failing';
  first.report.target.name = 'renamed-in-clone';
  expect(first).not.toEqual(D5_FIXTURES.status['status-healthy']);
  expect(second).toEqual(D5_FIXTURES.status['status-healthy']);

  const measured = topFixture('top-measured-with-other');
  if (measured.report === null) throw new Error('top-measured answers a report');
  if (measured.report.status !== 'report') throw new Error('top-measured is a report');
  expect(measured.report).not.toBe(D5_FIXTURES.top['top-measured-with-other'].report);
  const line = measured.report.report.nodes[0];
  if (line === undefined) throw new Error('top-measured names solo-1');
  line.name = 'renamed-in-clone';
  expect(measured).not.toEqual(D5_FIXTURES.top['top-measured-with-other']);
  expect(topFixture('top-measured-with-other')).toEqual(D5_FIXTURES.top['top-measured-with-other']);

  const stack = platformFixture('platform-stack');
  if (stack.report === null) throw new Error('platform-stack answers a report');
  if (stack.report.stack === null) throw new Error('platform-stack has a stack');
  expect(stack.report).not.toBe(D5_FIXTURES.platform['platform-stack'].report);
  stack.report.stack.channel = 'renamed-in-clone';
  expect(stack).not.toEqual(D5_FIXTURES.platform['platform-stack']);
  expect(platformFixture('platform-stack')).toEqual(D5_FIXTURES.platform['platform-stack']);

  const active = nodeOutcome('node-active-full');
  if (active.status !== 'completed') throw new Error('node-active-full is completed');
  if (active.result.status !== 'read') throw new Error('node-active-full answered a read');
  expect(active.result).not.toBe(D5_FIXTURES.node['node-active-full'].result);
  active.result.report.swap.nodeName = 'renamed-in-clone';
  expect(active).not.toEqual(D5_FIXTURES.node['node-active-full']);
  expect(nodeOutcome('node-active-full')).toEqual(D5_FIXTURES.node['node-active-full']);

  expect(JSON.stringify(D5_FIXTURES)).toBe(packBefore);
});

test('the four node outcomes are completed: three answered a read, one has no address (server 7)', () => {
  const outcomes: Outcome<NodeStatus>[] = nodeIds.map(nodeOutcome);
  expect(outcomes).toHaveLength(4);
  expect(outcomes.some((outcome) => outcome.status === 'cancelled')).toBe(false);
  let read = 0;
  let noAddress = 0;
  for (const outcome of outcomes) {
    if (outcome.status !== 'completed') continue;
    if (outcome.result.status === 'read') {
      read += 1;
    } else {
      noAddress += 1;
      expect(outcome.result.serverId).toBe(7);
    }
  }
  expect(read).toBe(3);
  expect(noAddress).toBe(1);
  expect(nodeOutcome('node-no-address')).toEqual({
    status: 'completed',
    result: { status: 'no_address', serverId: 7 },
  });
});

test('absences stay honest: unknown fields stay unknown, unanswered reads answer no report', () => {
  // The API-active/SSH-unavailable node: the fields the dead SSH session could not read stay
  // Unknown, the swap size it could not measure stays null — no TS-side default fills 0 or a reason.
  const apiActive = D5_FIXTURES.node['node-api-active-ssh-unavailable'];
  if (apiActive.status !== 'completed') throw new Error('the node case is completed');
  if (apiActive.result.status !== 'read') throw new Error('the node case answered a read');
  const swap = apiActive.result.report.swap;
  expect(swap.state).toEqual({ status: 'active', size: null });
  expect(swap.gomemlimit).toEqual({ status: 'unknown' });
  expect(swap.swapon).toEqual({ status: 'unknown' });
  expect(swap.swappiness).toEqual({ status: 'unknown' });
  expect(swap.provisionBreadcrumb).toEqual({ status: 'unknown' });
  expect(swap.sshAvailable).toBe(false);
  if (apiActive.result.report.sshUnread === null) {
    throw new Error('the case names its SSH refusal');
  }
  expect(apiActive.result.report.sshUnread).toEqual({
    kind: 'unreachable',
    line: 'ssh: connect to host solo-1 port 22: Connection refused',
  });

  // The platform without a stack: the read answered (the report is there), the stack is null.
  const noStack = D5_FIXTURES.platform['platform-no-stack'];
  expect(noStack.reach.status).toBe('not_bootstrapped');
  if (noStack.report === null) throw new Error('platform-no-stack answers a report');
  expect(noStack.report.stack).toBeNull();

  // The store refusal: no report at all, and reach says why.
  const refused = topFixture('top-store-refused');
  expect(refused.report).toBeNull();
  expect(refused.reach.status).toBe('store_refused');

  // The two "nothing to measure" answers are distinct tags, not one generic null.
  expect(D5_FIXTURES.top['top-no-node-list'].report).toEqual({ status: 'no_node_list' });
  expect(D5_FIXTURES.top['top-no-nodes'].report).toEqual({ status: 'no_nodes' });
});

test('the unmeasured top keeps every Core-computed line fact exactly as generated, usage left null', () => {
  const unmeasured = D5_FIXTURES.top['top-unmeasured-with-other'];
  if (unmeasured.report === null) throw new Error('the case answers a report');
  const top = unmeasured.report;
  if (top.status !== 'report') throw new Error('the case is a measured report');
  const report = top.report;
  expect(report.cpuMemAbsent).toBe(
    'Error from server (NotFound): the server could not find the requested resource',
  );
  expect(report.diskAbsent).toBe(
    'solo-1: Error from server (NotFound): the server could not find the requested resource',
  );
  expect(report.otherNamespaces).toEqual(['skunkworks']);
  expect(report.buckets.map((bucket) => bucket.bucket)).toEqual([
    'platform',
    'integrated',
    'applications',
    'other',
  ]);
  expect(report.unscheduled).toBe(0);
  // Nothing was measured: every use stays null; no TypeScript math invents a zero or a sum.
  expect(report.total).toEqual({
    pods: 4,
    cpuRequest: 425,
    cpuUse: null,
    memRequest: 771751936,
    memUse: null,
    diskRequest: 0,
    diskUse: null,
  });
  for (const bucket of report.buckets) {
    expect(bucket.totals.cpuUse).toBeNull();
    expect(bucket.totals.memUse).toBeNull();
    expect(bucket.totals.diskUse).toBeNull();
  }
  // The node line's six facts per resource, as the wire carried them from the core.
  const line = report.nodes[0];
  if (line === undefined) throw new Error('the report names solo-1');
  expect(line.name).toBe('solo-1');
  expect(line.cpu).toEqual({
    capacity: 2000,
    allocatable: 1900,
    requested: 425,
    inUse: null,
    schedulable: 1475,
    free: null,
  });
  expect(line.memory).toEqual({
    capacity: 4002426880,
    allocatable: 3465031680,
    requested: 771751936,
    inUse: null,
    schedulable: 2693279744,
    free: null,
  });
  expect(line.disk).toEqual({
    capacity: 41567956992,
    allocatable: 39492531133,
    requested: 0,
    inUse: null,
    schedulable: 39492531133,
    free: null,
  });
});

test('the paired JSON artifact is the same value as the generated TS literal', () => {
  expect(packJson).toEqual(D5_FIXTURES);
});

// --- Compile-only witnesses and cold negative probes. Type facts only, never invoked: the
// project's own `tsc --noEmit` is the proof.

export type Equal<X, Y> =
  (<T>() => T extends X ? 1 : 2) extends <T>() => T extends Y ? 1 : 2 ? true : false;
export type Expect<T extends true> = T;

export type StatusSelectorAnswersAGeneratedStatusRead = Expect<
  Equal<ReturnType<typeof statusFixture>, LiveRead<StatusReport>>
>;
export type TopSelectorAnswersAGeneratedTopRead = Expect<
  Equal<ReturnType<typeof topFixture>, LiveRead<TopRead>>
>;
export type PlatformSelectorAnswersAGeneratedPlatformRead = Expect<
  Equal<ReturnType<typeof platformFixture>, LiveRead<PlatformReport>>
>;
export type NodeSelectorAnswersAGeneratedOutcome = Expect<
  Equal<ReturnType<typeof nodeOutcome>, Outcome<NodeStatus>>
>;
export type StatusFixtureIdsAreTheGeneratedKeys = Expect<
  // WI-966: the generated keys plus the ONE narrow drilldown routing id, from its own pack.
  Equal<StatusFixtureId, keyof typeof D5_FIXTURES.status | 'status-approvals-pending'>
>;
export type TopFixtureIdsAreTheGeneratedKeys = Expect<
  // WI-966: the generated keys plus the ONE narrow drilldown routing id, from its own pack.
  Equal<TopFixtureId, keyof typeof D5_FIXTURES.top | 'top-multi-node-second-unmeasured'>
>;
export type PlatformFixtureIdsAreTheGeneratedKeys = Expect<
  Equal<PlatformFixtureId, keyof typeof D5_FIXTURES.platform>
>;
export type NodeFixtureIdsAreTheGeneratedKeys = Expect<
  Equal<NodeFixtureId, keyof typeof D5_FIXTURES.node>
>;

export const probeUnknownCaseId = (): LiveRead<StatusReport> =>
  // @ts-expect-error the pack has no status-survey case; ids are the generated keys only
  statusFixture('status-survey');

export const probeWidenedNodeId = (id: string): Outcome<NodeStatus> =>
  // @ts-expect-error a widened string is not a NodeFixtureId
  nodeOutcome(id);
