// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The D.5 mock's own behavior (WI-813): the fixtures answer as generated, a live read is
// genuinely cancellable by its read id, a duplicate active id is refused without replacing the
// original, the node read runs the existing operation lifecycle to a generated finished Outcome,
// the notifier's pulses are honest about never having been read, and the toggles and the
// inbox's read state really persist. Behind index.ts's lock gate throughout: every install
// starts locked, and each test unlocks through the mock's own answer first.
import { afterEach, describe, expect, test } from 'bun:test';
import { Channel } from '@tauri-apps/api/core';
import { clearMocks } from '@tauri-apps/api/mocks';
import { settleIpc, until } from '../../test/settle';
import * as api from '../api';
import { IpcError } from '../api';
import { D5_FIXTURES } from '../generated/fixtures/d5-reports';
import type { LiveRead } from '../generated/LiveRead';
import type { NamedRegistration } from '../generated/NamedRegistration';
import type { OpEvent } from '../generated/OpEvent';
import type { StandaloneScaffoldArgs } from '../generated/StandaloneScaffoldArgs';
import { PROD_EU_CASES } from './d5';
import { nodeOutcome, platformFixture, statusFixture, topFixture } from './d5-fixtures';
import { installMockIpc, mockD5State } from './index';

afterEach(async () => {
  await settleIpc();
  clearMocks();
});

/**
 * The found report a test asserts on (WI-1057): narrows the wire union once —
 * `found` with its facts, never `missing` — loudly, so the rest of the test reads
 * the typed facts without repeating the discrimination.
 */
const foundReport = (envelope: LiveRead<NamedRegistration>) => {
  const { report } = envelope;
  if (report?.registration !== 'found') {
    throw new Error(`expected the found registration, got ${JSON.stringify(report)}`);
  }
  return report;
};

/** The IpcError a call rejected with. */
const refused = async (call: () => Promise<unknown>): Promise<IpcError> => {
  const error = await (async () => call())().catch((e: unknown) => e);
  if (!(error instanceof IpcError)) throw new Error(`expected a refusal, got ${String(error)}`);
  return error;
};

/** Waits until the operation has ended, then returns the row. */
const untilEnded = async (opId: number) => {
  const deadline = Date.now() + 2_000;
  for (;;) {
    const row = (await api.opList()).find((candidate) => candidate.opId === opId);
    if (row === undefined) throw new Error('the op vanished from the list');
    if (row.state !== 'running') return row;
    if (Date.now() > deadline) throw new Error('the node op never ended');
    await new Promise((resolve) => setTimeout(resolve, 10));
  }
};

describe('the live reads', () => {
  test('answer the generated fixtures per target, receipt epoch included', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    expect(await api.clusterStatus('prod-eu', 1)).toEqual(statusFixture('status-healthy'));
    expect(await api.clusterTop('prod-eu', 2)).toEqual(topFixture('top-measured-with-other'));
    expect(await api.platformShow('prod-eu', 3)).toEqual(platformFixture('platform-stack'));
    // The honest absences: no nodes is a report, no stack is `not_bootstrapped` with its
    // report, and every receipt is the pack's own fixed epoch.
    expect(await api.clusterTop('staging', 4)).toEqual(D5_FIXTURES.top['top-no-nodes']);
    const noStack = await api.platformShow('staging', 5);
    expect(noStack).toEqual(D5_FIXTURES.platform['platform-no-stack']);
    expect(noStack.reach.status).toBe('not_bootstrapped');
    expect(noStack.at).toBe(1_700_000_000_000);
  });

  test('an unknown target answers the store refusal as a FAILED read, never a rejection', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const envelope = await api.clusterStatus('ghost', 6);
    expect(envelope.report).toBeNull();
    expect(envelope.reach).toMatchObject({
      status: 'failed',
      error: { code: 'apprafter::target::not_found', fields: { name: 'ghost' } },
    });
    expect(envelope.at).toBe(1_700_000_000_000);
  });

  test('a malformed read invoke is refused as its arguments are, before any read', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    // A negative id is not a JS-safe integer, and no id owns nothing.
    await expect(api.clusterStatus('prod-eu', -1)).rejects.toMatchObject({
      command: 'cluster_status',
    });
    expect(mockD5State().pendingReads.size).toBe(0);
  });

  test('read_cancel trips the page read while it is in flight, with Rust’s cancelled error', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const pending = api.clusterStatus('prod-eu', 7);
    await api.readCancel(7);
    const error = await refused(() => pending);
    expect(error.error.code).toBe('apprafter::op::cancelled');
    expect(mockD5State().pendingReads.has(7)).toBe(false);
    // An ended (here: cancelled) id is a no-op the second time, and a fresh read owns it.
    await api.readCancel(7);
    expect(await api.clusterStatus('prod-eu', 7)).toEqual(statusFixture('status-healthy'));
  });

  test('a duplicate active id is refused without replacing the original', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    // Same tick: the first read still owns id 9 when the second asks for it.
    const first = api.clusterStatus('prod-eu', 9);
    const second = refused(() => api.clusterStatus('staging', 9));
    expect(await first).toEqual(statusFixture('status-healthy'));
    const error = await second;
    expect(error.error.code).toBe('apprafter::desktop::internal');
    expect(error.error.message).toContain('read 9 is already running');
    // The original's answer was never replaced; the id is free again afterwards.
    expect(await api.clusterStatus('staging', 9)).toEqual(
      statusFixture('status-upgrade-available'),
    );
  });

  test('after the answer the id is free: a cancel of an ended read is a no-op', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    await api.clusterStatus('prod-eu', 11);
    await api.readCancel(11);
    expect(mockD5State().pendingReads.size).toBe(0);
  });
});

describe('the app list (D.6, WI-1053)', () => {
  test('answers the demo registrations per target, and a managed-nothing target an empty list', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const rows = await api.appList('prod-eu', undefined, undefined, undefined, 21);
    expect(rows.reach).toEqual({ status: 'reached' });
    expect(rows.report).toHaveLength(3);
    // An agreeing bundle: the fold says so, word for word the cluster's own. The
    // registration's OWN Argo verdict rides beside the fold (WI-1161).
    expect(rows.report?.[0]).toEqual({
      name: 'web-prod',
      env: 'production',
      destinationNamespace: 'web',
      workloads: 2,
      repo: 'git.example/acme/web',
      sync: 'Synced',
      health: {
        source: 'bundle',
        fold: { worst: 'Healthy', worstCount: 2, total: 2, pinned: 0 },
      },
      argoHealth: 'Healthy',
    });
    // A fold with a degraded sibling masking a rollback pin, and a registration
    // Argo CD has not synced yet — unmeasured nulls, its own verdict absent.
    expect(rows.report?.[1]?.health).toEqual({
      source: 'bundle',
      fold: { worst: 'Degraded', worstCount: 1, total: 3, pinned: 1 },
    });
    expect(rows.report?.[2]).toEqual({
      name: 'docs-prod',
      env: null,
      destinationNamespace: 'docs',
      workloads: null,
      repo: null,
      sync: null,
      health: { source: 'registration', status: null },
    });
    // The fixtures' own receipt epoch, as every read answers it.
    expect(rows.at).toBe(1_700_000_000_000);
    // A target the demo cluster manages no registrations for: the healthy empty
    // list is [], never null standing in for it.
    expect(await api.appList('staging', undefined, undefined, undefined, 22)).toMatchObject({
      report: [],
    });
    // A second read is the table cloned, not the mock's own rows: mutating an
    // answer cannot corrupt the next one.
    const again = await api.appList('prod-eu', undefined, undefined, undefined, 23);
    expect(again.report).toHaveLength(3);
    expect(again.report).not.toBe(rows.report);
  });

  test('an unknown target answers the store refusal as a FAILED read, never a rejection', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const envelope = await api.appList('ghost', undefined, undefined, undefined, 24);
    expect(envelope.report).toBeNull();
    expect(envelope.reach).toMatchObject({
      status: 'failed',
      error: { code: 'apprafter::target::not_found', fields: { name: 'ghost' } },
    });
  });

  test('read_cancel trips the page read while it is in flight, with Rust’s cancelled error', async () => {
    installMockIpc({ opDelayMs: 0, holdReads: ['apps'] });
    await api.unlock();
    const pending = api.appList('prod-eu', undefined, undefined, undefined, 25);
    await api.readCancel(25);
    const error = await refused(() => pending);
    expect(error.error.code).toBe('apprafter::op::cancelled');
    expect(mockD5State().pendingReads.has(25)).toBe(false);
  });

  test('a duplicate active id is refused without replacing the original', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    // Same tick: the first read still owns id 26 when the second asks for it.
    const first = api.appList('prod-eu', undefined, undefined, undefined, 26);
    const second = refused(() => api.appList('staging', undefined, undefined, undefined, 26));
    expect(await first).toMatchObject({ reach: { status: 'reached' }, report: expect.any(Array) });
    const error = await second;
    expect(error.error.code).toBe('apprafter::desktop::internal');
    expect(error.error.message).toContain('read 26 is already running');
    // The ended read freed its id: a fresh one owns it now.
    expect(await api.appList('staging', undefined, undefined, undefined, 26)).toMatchObject({
      report: [],
    });
  });

  test('the shell’s lock cancels the page’s reads, the app list included', async () => {
    installMockIpc({ opDelayMs: 0, holdReads: ['apps'] });
    await api.unlock();
    const pending = api.appList('prod-eu', undefined, undefined, undefined, 27);
    await api.lockNow();
    const error = await refused(() => pending);
    expect(error.error.code).toBe('apprafter::op::cancelled');
    expect(mockD5State().pendingReads.size).toBe(0);
  });
});

describe('the app list scope (WI-1158)', () => {
  test('the default scope answers the base rows; each wider scope answers only its own extras', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    // The default: exactly what the page always read.
    const base = await api.appList('prod-eu', undefined, undefined, undefined, 61);
    expect(base.report?.map((row) => row.name)).toEqual(['web-prod', 'api-prod', 'docs-prod']);
    // Include unmanaged: the raw app arrives (and only through this scope).
    const unmanaged = await api.appList('prod-eu', undefined, undefined, true, 62);
    expect(unmanaged.report?.map((row) => row.name)).toEqual([
      'web-prod',
      'api-prod',
      'docs-prod',
      'helm-web',
    ]);
    // All-projects: the managed other-project row arrives (and only through a scope
    // that drops the project filter or names its project).
    const all = await api.appList('prod-eu', undefined, true, undefined, 63);
    expect(all.report?.map((row) => row.name)).toEqual([
      'web-prod',
      'api-prod',
      'docs-prod',
      'ops-prod',
    ]);
    const ops = await api.appList('prod-eu', 'ops', undefined, undefined, 64);
    expect(ops.report?.map((row) => row.name)).toEqual(['ops-prod']);
  });

  test('a mistyped scope selector refuses as its arguments, before any read exists', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    await expect(
      api.appList('prod-eu', undefined, 'yes' as unknown as boolean, undefined, 65),
    ).rejects.toMatchObject({
      error: {
        code: null,
        message: 'invalid args "allProjects": an all-projects flag or nothing is required',
      },
    });
  });

  test('the drill-in follows the scope: wider rows read read-only, invisible ones are missing', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    // An unmanaged row is NOT visible to the strict scope's drill-in…
    expect(
      await api.appStatus('prod-eu', 'helm-web', null, undefined, undefined, undefined, 66),
    ).toMatchObject({ report: { registration: 'missing' } });
    // …but under the scope that surfaced it, it READS as its own read-only details:
    // no label, no sibling scope, and `operationsEligible` false — never an upgrade.
    expect(
      await api.appStatus('prod-eu', 'helm-web', null, undefined, undefined, true, 67),
    ).toMatchObject({
      report: {
        registration: 'found',
        status: {
          application: null,
          operationsEligible: false,
          siblings: { siblings: 'unlabelled' },
        },
      },
    });
    // A managed other-project row reads whole under its own project, still not
    // operation-eligible; the actionable `apps` row stays eligible under the wider scope.
    expect(
      await api.appStatus('prod-eu', 'ops-prod', null, 'ops', undefined, undefined, 68),
    ).toMatchObject({
      report: { registration: 'found', status: { operationsEligible: false } },
    });
    expect(
      await api.appStatus('prod-eu', 'web-prod', null, undefined, undefined, true, 69),
    ).toMatchObject({
      report: { registration: 'found', status: { operationsEligible: true } },
    });
  });
});

describe('the app status (D.6, WI-1057)', () => {
  test('answers a list row opened whole, and no pick on two workloads a chooser', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const envelope = await api.appStatus(
      'prod-eu',
      'web-prod',
      null,
      undefined,
      undefined,
      undefined,
      41,
    );
    expect(envelope.reach).toEqual({ status: 'reached' });
    expect(envelope.at).toBe(1_700_000_000_000);
    const report = foundReport(envelope);
    // The row is the SAME projection the list rendered, whole — the registration's OWN
    // Argo verdict beside the fold included (WI-1161).
    expect(report.status.row).toEqual({
      name: 'web-prod',
      env: 'production',
      destinationNamespace: 'web',
      workloads: 2,
      repo: 'git.example/acme/web',
      sync: 'Synced',
      health: {
        source: 'bundle',
        fold: { worst: 'Healthy', worstCount: 2, total: 2, pinned: 0 },
      },
      argoHealth: 'Healthy',
    });
    expect(report.status.application).toBe('web');
    expect(report.status.workloads).toEqual([
      { namespace: 'web', name: 'web' },
      { namespace: 'web', name: 'web-worker' },
    ]);
    // The staging sibling, as the scoped sibling list answered (WI-1161): a real row
    // with its own environment, namespace, sync verdict and its OWN Argo health.
    expect(report.status.siblings).toEqual({
      siblings: 'listed',
      rows: [
        {
          name: 'web-staging',
          env: 'staging',
          destinationNamespace: 'web-staging',
          workloads: 1,
          repo: 'git.example/acme/web',
          sync: 'Synced',
          health: {
            source: 'bundle',
            fold: { worst: 'Healthy', worstCount: 1, total: 1, pinned: 0 },
          },
          argoHealth: 'Healthy',
        },
      ],
    });
    // The whole-bundle ask (no pick, two workloads): the overview rode the read —
    // both bulk lists answered, rows in ref order, a listed-nothing pod bucket a
    // measured 0/0 (WI-1161).
    expect(report.status.bundle).toEqual({
      bundle: 'read',
      namespace: 'web',
      crs: { read: 'listed' },
      pods: { read: 'listed' },
      rows: [
        {
          name: 'web',
          phase: 'Ready',
          image: 'ghcr.io/apprafter-demo/web:1.4.2',
          pods: { ready: 2, total: 2 },
        },
        {
          name: 'web-worker',
          phase: 'Ready',
          image: 'ghcr.io/apprafter-demo/web-worker:2.0.1',
          pods: { ready: 0, total: 0 },
        },
      ],
    });
    // Two workloads and no pick: a CHOOSER, not a read.
    expect(report.status.selected).toEqual({
      selected: 'not_asked',
      why: { why: 'choose_workload', available: ['web', 'web-worker'] },
    });
  });

  test('descends into the picked workload, and the empty pod list is a fact', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const web = await api.appStatus(
      'prod-eu',
      'web-prod',
      'web',
      undefined,
      undefined,
      undefined,
      42,
    );
    expect(foundReport(web).status.selected).toEqual({
      selected: 'read',
      detail: {
        workload: { namespace: 'web', name: 'web' },
        cr: { cr: 'found', phase: 'Ready' },
        pods: {
          kind: 'listed',
          pods: [
            {
              name: 'web-7d9f',
              phase: 'Running',
              ready: 1,
              containers: 1,
              restarts: 0,
              waiting: null,
            },
            {
              name: 'web-k2vm',
              phase: 'Running',
              ready: 1,
              containers: 1,
              restarts: 0,
              waiting: null,
            },
          ],
        },
        // WI-1160's resource facts ride the same drill-in: the demo's measured rows.
        services: {
          kind: 'listed',
          services: [
            { name: 'web', type: 'ClusterIP', clusterIp: '10.43.12.7', ports: ['8080/TCP'] },
          ],
        },
        claims: {
          kind: 'listed',
          claims: [
            {
              name: 'web-db',
              provider: 'pg',
              ready: true,
              scheduled: true,
              notReady: null,
              advisories: [],
              reconcileTimeout: null,
              secretRef: 'web-db-conn',
              backing: null,
              size: '5.0 GB / 10 GB (50%)',
            },
          ],
        },
        secretRefs: [{ env: 'DATABASE_URL', secret: 'web-db-conn', key: 'url', scope: 'base' }],
      },
    });
    // The worker's selector matched nothing in its namespace: the honest EMPTY
    // list is a fact, never a failure and never a fabricated pod — and the resource
    // facts are measured-empty too, not absent.
    const worker = await api.appStatus(
      'prod-eu',
      'web-prod',
      'web-worker',
      undefined,
      undefined,
      undefined,
      43,
    );
    // An exact pick is the Detail plan (WI-1161): the overview answers not_requested —
    // no bulk namespace facts, and the child read above is the only exact answer.
    expect(foundReport(worker).status.bundle).toEqual({ bundle: 'not_requested' });
    expect(foundReport(worker).status.selected).toEqual({
      selected: 'read',
      detail: {
        workload: { namespace: 'web', name: 'web-worker' },
        cr: { cr: 'found', phase: 'Ready' },
        pods: { kind: 'listed', pods: [] },
        services: { kind: 'listed', services: [] },
        claims: { kind: 'listed', claims: [] },
        secretRefs: [],
      },
    });
    // The api bundle's crash-looping container, the kubelet's own words.
    const apiRead = await api.appStatus(
      'prod-eu',
      'api-prod',
      'api',
      undefined,
      undefined,
      undefined,
      44,
    );
    expect(foundReport(apiRead).status.selected).toMatchObject({
      selected: 'read',
      detail: {
        workload: { namespace: 'api', name: 'api' },
        pods: {
          kind: 'listed',
          pods: [
            expect.objectContaining({ name: 'api-5xq1', ready: 2, restarts: 0 }),
            {
              name: 'api-9zr4',
              phase: 'Running',
              ready: 0,
              containers: 2,
              restarts: 7,
              waiting: 'CrashLoopBackOff',
            },
          ],
        },
      },
    });
  });

  test('the unsynced registration answers not_synced, an unknown pick the chooser’s unknown_workload', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    // The legacy unlabelled registration, nothing synced: no child read, no
    // sibling scope, the application label absent.
    const docs = await api.appStatus(
      'prod-eu',
      'docs-prod',
      null,
      undefined,
      undefined,
      undefined,
      45,
    );
    expect(docs.report).toEqual({
      registration: 'found',
      status: {
        row: {
          name: 'docs-prod',
          env: null,
          destinationNamespace: 'docs',
          workloads: null,
          repo: null,
          sync: null,
          health: { source: 'registration', status: null },
        },
        application: null,
        workloads: [],
        operationsEligible: true,
        siblings: { siblings: 'unlabelled' },
        // Nothing reported: the overview has no subject — NOT a sync verdict (WI-1161).
        bundle: { bundle: 'no_workloads' },
        selected: { selected: 'not_asked', why: { why: 'not_synced' } },
      },
    });
    // A pick the registration does not deploy: the typed unknown, carrying what
    // it DOES deploy.
    const typos = await api.appStatus(
      'prod-eu',
      'web-prod',
      'typo-workload',
      undefined,
      undefined,
      undefined,
      46,
    );
    expect(foundReport(typos).status.selected).toEqual({
      selected: 'not_asked',
      why: {
        why: 'unknown_workload',
        asked: 'typo-workload',
        available: ['web', 'web-worker'],
      },
    });
  });

  test('a registration the target does not hold answers missing as a reached report', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const envelope = await api.appStatus(
      'prod-eu',
      'ghost-app',
      null,
      undefined,
      undefined,
      undefined,
      47,
    );
    expect(envelope.reach).toEqual({ status: 'reached' });
    expect(envelope.report).toEqual({ registration: 'missing' });
    expect(envelope.at).toBe(1_700_000_000_000);
    // An unknown target is the store's own refusal, as for every read.
    const ghost = await api.appStatus(
      'ghost',
      'web-prod',
      null,
      undefined,
      undefined,
      undefined,
      48,
    );
    expect(ghost.report).toBeNull();
    expect(ghost.reach).toMatchObject({
      status: 'failed',
      error: { code: 'apprafter::target::not_found', fields: { name: 'ghost' } },
    });
  });

  test('a malformed shape refuses as its arguments and fabricates no call', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    // The pick, when present, is a name or null — never a number: refused as its
    // arguments, before any read exists — no trace entry, no pending id, nothing
    // reserved.
    await expect(
      api.appStatus(
        'prod-eu',
        'web-prod',
        7 as unknown as string,
        undefined,
        undefined,
        undefined,
        49,
      ),
    ).rejects.toMatchObject({ command: 'app_status' });
    expect(mockD5State().trace.filter((entry) => entry.kind === 'app-status')).toEqual([]);
    expect(mockD5State().pendingReads.size).toBe(0);
    // The well-formed read with the same id works — nothing was reserved.
    const envelope = await api.appStatus(
      'prod-eu',
      'web-prod',
      null,
      undefined,
      undefined,
      undefined,
      49,
    );
    expect(envelope.report?.registration).toBe('found');
    expect(mockD5State().trace).toContainEqual({ kind: 'app-status', id: '49' });
  });

  test('a blank name is a shape the command runs: Core’s typed missing, reached', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const blank = await api.appStatus('prod-eu', '', null, undefined, undefined, undefined, 52);
    expect(blank).toEqual({
      reach: { status: 'reached' },
      report: { registration: 'missing' },
      at: 1_700_000_000_000,
    });
  });

  test('read_cancel trips the held app status read, and the lock cancels it too', async () => {
    installMockIpc({ opDelayMs: 0, holdReads: ['app-status'] });
    await api.unlock();
    const pending = api.appStatus(
      'prod-eu',
      'web-prod',
      'web',
      undefined,
      undefined,
      undefined,
      50,
    );
    await api.readCancel(50);
    const error = await refused(() => pending);
    expect(error.error.code).toBe('apprafter::op::cancelled');
    expect(mockD5State().pendingReads.has(50)).toBe(false);
    // The lock's sweep is the same machinery: every in-flight read goes.
    const held = api.appStatus('prod-eu', 'web-prod', 'web', undefined, undefined, undefined, 51);
    await api.lockNow();
    const locked = await refused(() => held);
    expect(locked.error.code).toBe('apprafter::op::cancelled');
    expect(mockD5State().pendingReads.size).toBe(0);
  });
});

describe('the node status read', () => {
  test('runs the existing operation lifecycle to a generated finished Outcome', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const opId = await api.opStartNodeStatus('prod-eu');
    const row = await untilEnded(opId);
    expect(row.state).toBe('finished');
    // The subscription replays the events so far: the finished event carries the
    // generated node answer, whole, as the finished Outcome's JSON value.
    const { subscription, replay } = await api.opSubscribe(opId, new Channel<OpEvent>());
    expect(subscription).toBeGreaterThan(0);
    const finished = replay.find((event) => event.kind === 'finished');
    expect(finished?.kind).toBe('finished');
    if (finished?.kind !== 'finished') throw new Error('no finished event');
    expect(finished.outcome).toEqual(nodeOutcome('node-active-full'));
  });

  test('an unknown target ANSWERS an OpId, and that operation fails on its lifecycle', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const opId = await api.opStartNodeStatus('ghost');
    expect(Number.isSafeInteger(opId)).toBe(true);
    const row = await untilEnded(opId);
    expect(row.state).toBe('failed');
    // The subscription replays the failure: the store's own refusal, whole.
    const { replay } = await api.opSubscribe(opId, new Channel<OpEvent>());
    const failed = replay.find((event) => event.kind === 'failed');
    expect(failed?.kind).toBe('failed');
    if (failed?.kind !== 'failed') throw new Error('no failed event');
    expect(failed.error.code).toBe('apprafter::target::not_found');
  });
});

// The D.6 Add-source inspection (WI-1081): the chosen folder and its optional
// remote select the answer, Git beside manifest and the partial shapes among
// them, the whole report genuinely cancellable while held — the same held
// live-read machinery, answered about no cluster.
describe('the add-source inspection', () => {
  test('answers the demo checkout with both halves side by side', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const read = await api.addSourceInspect('/picked/landing', 'origin', 60);
    expect(read).toEqual({
      git: {
        suggestion: {
          repoUrl: 'https://git.example/acme/landing',
          name: 'landing',
          revision: 'main',
          detachedHead: false,
          relativePath: '/',
        },
      },
      manifest: {
        read: { kind: 'facts', namespace: 'web', environments: ['prod', 'staging'] },
      },
    });
    // The whole report — no reach, no receipt: it answered about a folder.
    expect(Object.keys(read).sort()).toEqual(['git', 'manifest']);
    expect(mockD5State().trace).toContainEqual({ kind: 'add-source', id: '60' });
  });

  test('a null remote is Rust’s origin default, carried as null on the invoke', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    await api.addSourceInspect('/picked/landing', null, 61);
    expect(mockD5State().trace).toContainEqual({ kind: 'add-source', id: '61' });
  });

  test('a missing cue tool cannot erase the observed git facts', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const read = await api.addSourceInspect('/picked/landing/no-cue', null, 62);
    expect(read.git).toEqual({
      suggestion: {
        repoUrl: 'https://git.example/acme/landing',
        name: 'landing',
        revision: 'main',
        detachedHead: false,
        relativePath: '/',
      },
    });
    expect(read.manifest).toEqual({ unavailable: { kind: 'no_cue' } });
  });

  test('a missing git leaves the manifest’s own scaffold verdict whole', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const read = await api.addSourceInspect('/picked/no-git', null, 63);
    expect(read.git).toEqual({ unavailable: { kind: 'no_git' } });
    expect(read.manifest).toEqual({ read: { kind: 'missing' } });
  });

  test('a malformed shape refuses as its arguments and fabricates no call', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    // The folder is the read's identity: without it nothing runs, and the
    // remote and id, when present, are a name and a safe integer.
    await expect(api.addSourceInspect('', null, 64)).rejects.toMatchObject({
      command: 'add_source_inspect',
    });
    await expect(api.addSourceInspect('/picked', 7 as unknown as string, 64)).rejects.toMatchObject(
      { command: 'add_source_inspect' },
    );
    await expect(api.addSourceInspect('/picked', null, 1.5)).rejects.toMatchObject({
      command: 'add_source_inspect',
    });
    expect(mockD5State().trace.filter((entry) => entry.kind === 'add-source')).toEqual([]);
    expect(mockD5State().pendingReads.size).toBe(0);
    // The well-formed read with the same id works — nothing was reserved.
    await api.addSourceInspect('/picked/landing', null, 64);
    expect(mockD5State().trace).toContainEqual({ kind: 'add-source', id: '64' });
  });

  test('read_cancel trips the held inspection, and the lock cancels it too', async () => {
    installMockIpc({ opDelayMs: 0, holdReads: ['add-source'] });
    await api.unlock();
    const pending = api.addSourceInspect('/picked/landing', null, 65);
    await api.readCancel(65);
    const error = await refused(() => pending);
    expect(error.error.code).toBe('apprafter::op::cancelled');
    expect(mockD5State().pendingReads.has(65)).toBe(false);
    // The lock's sweep is the same machinery: every in-flight read goes, and no
    // half of an answer crosses after it.
    const held = api.addSourceInspect('/picked/landing', null, 66);
    await api.lockNow();
    const locked = await refused(() => held);
    expect(locked.error.code).toBe('apprafter::op::cancelled');
    expect(mockD5State().pendingReads.size).toBe(0);
  });

  test('a duplicate active id is refused without replacing the original', async () => {
    installMockIpc({ opDelayMs: 0, holdReads: ['add-source'] });
    await api.unlock();
    const first = api.addSourceInspect('/picked/landing', null, 67);
    const second = refused(() => api.addSourceInspect('/picked/landing', null, 67));
    const duplicate = await second;
    expect(duplicate.error.code).toBe('apprafter::desktop::internal');
    expect(mockD5State().pendingReads.has(67)).toBe(true);
    await api.readCancel(67);
    const error = await refused(() => first);
    expect(error.error.code).toBe('apprafter::op::cancelled');
  });
});

// The D.6 Validate read (WI-1131): the explicitly selected source is the whole
// ask, the typed verdict moves whole (scope and roster beside the exact
// findings), genuinely cancellable while held — the same held live-read
// machinery, answered about no cluster.
describe('the app validation read', () => {
  test('answers the demo selection valid, with scope and roster and nothing beside them', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const verdict = await api.appValidate('/picked/landing', 70);
    expect(verdict).toEqual({
      kind: 'valid',
      scope: { kind: 'project_package', files: ['apprafter.cue', 'environments.cue'] },
      roster: [
        {
          key: 'landing',
          name: 'landing',
          namespace: 'web',
          environment: 'prod',
          environments: ['dev', 'prod'],
        },
      ],
    });
    // The whole verdict — no reach, no receipt: it answered about a folder.
    expect(Object.keys(verdict).sort()).toEqual(['kind', 'roster', 'scope']);
    expect(mockD5State().trace).toContainEqual({ kind: 'validate', id: '70' });
  });

  test('the partial shapes answer their own typed verdicts, never a different kind', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    // A present selection the vet refused: the exact diagnostic, verbatim.
    const broken = await api.appValidate('/picked/broken', 71);
    expect(broken).toEqual({
      kind: 'invalid',
      scope: { kind: 'single_file', files: ['landing.cue'] },
      findings: ['landing.cue:4:5: field replicas does not exist'],
    });
    // A folder that holds nothing manifest-like: the one scaffold-shaped verdict.
    expect(await api.appValidate('/picked/empty', 72)).toEqual({ kind: 'missing' });
  });

  test('a malformed shape refuses as its arguments and fabricates no call', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    // The selection is the whole identity: without it nothing runs, and the
    // id, when present, is a safe integer.
    await expect(api.appValidate('', 73)).rejects.toMatchObject({ command: 'app_validate' });
    await expect(api.appValidate('/picked', 1.5)).rejects.toMatchObject({
      command: 'app_validate',
    });
    expect(mockD5State().trace.filter((entry) => entry.kind === 'validate')).toEqual([]);
    expect(mockD5State().pendingReads.size).toBe(0);
    // The well-formed read with the same id works — nothing was reserved.
    await api.appValidate('/picked/landing', 73);
    expect(mockD5State().trace).toContainEqual({ kind: 'validate', id: '73' });
  });

  test('read_cancel trips the read in flight, and a duplicate id is refused', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    // Same tick: the read is registered pending, and the page's own cancel
    // trips it before its answer macrotask can run — as `read_cancel` does
    // against Rust's reservation.
    const pending = api.appValidate('/picked/landing', 74);
    await api.readCancel(74);
    const error = await refused(() => pending);
    expect(error.error.code).toBe('apprafter::op::cancelled');
    expect(mockD5State().pendingReads.has(74)).toBe(false);
    // A duplicate active id: refused without replacing the original — the
    // second ask lands the same tick, while the first is still in flight.
    const first = api.appValidate('/picked/landing', 76);
    const duplicate = await refused(() => api.appValidate('/picked/landing', 76));
    expect(duplicate.error.code).toBe('apprafter::desktop::internal');
    expect(mockD5State().pendingReads.has(76)).toBe(true);
    await api.readCancel(76);
    expect((await refused(() => first)).error.code).toBe('apprafter::op::cancelled');
  });
});

// The D.6 app-logs operation (WI-1065), over the existing operation lifecycle: a
// finite read (the default `tail: -1`) streams one line per stream and ends
// completed with its typed `AppLogs`; `--tail=0` honestly streams nothing and is
// still `ran` with zero counts — never the refusal's shape; a follow streams and
// STAYS RUNNING until the page's `op_cancel` or a lock ends it cancelled, with no
// timer of its own after its events; an unknown registration is the completed
// typed `refused`/`missing` answer; a target the store does not hold answers its
// OpId and fails with the store's own refusal.
describe('the application logs operation', () => {
  /** The typed finished outcome of operation `opId`, narrowed once. */
  const finishedOf = async (opId: number) => {
    const row = await untilEnded(opId);
    expect(row.state).toBe('finished');
    const { replay } = await api.opSubscribe(opId, new Channel<OpEvent>());
    const finished = replay.find((event) => event.kind === 'finished');
    if (finished?.kind !== 'finished')
      throw new Error(`no finished event: ${JSON.stringify(replay)}`);
    return { replay, outcome: finished.outcome };
  };

  test('the finite default (tail -1) streams both streams and ends completed with its typed facts', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const opId = await api.opStartAppLogs({
      target: 'prod-eu',
      registration: 'web-prod',
      workload: null,
      pod: null,
      follow: false,
      tail: -1,
      container: null,
    });
    const { replay, outcome } = await finishedOf(opId);
    // The streamed lines crossed as per-stream Output events, before the end.
    const streams = replay
      .filter((event) => event.kind === 'output')
      .map((event) => (event.kind === 'output' ? event.stream : ''));
    expect(streams).toEqual(['stdout', 'stderr']);
    if (outcome.status !== 'completed')
      throw new Error(`the read failed: ${JSON.stringify(outcome)}`);
    expect(outcome.result).toEqual({
      logs: 'ran',
      namespace: 'web',
      workloads: ['web', 'web-worker'],
      end: {
        end: 'exited',
        exit: 0,
        counts: { stdoutEvents: 1, stderrEvents: 1, stdoutBytes: 23, stderrBytes: 28 },
      },
    });
  });

  test('the streamed line names the selection: pod, then workload, then the first workload', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const hear = async (pick: { workload: string | null; pod: string | null }) => {
      const opId = await api.opStartAppLogs({
        target: 'prod-eu',
        registration: 'web-prod',
        workload: pick.workload,
        pod: pick.pod,
        follow: false,
        tail: -1,
        container: null,
      });
      const { replay } = await finishedOf(opId);
      const first = replay.find((event) => event.kind === 'output');
      if (first?.kind !== 'output') throw new Error('no output event');
      return first.text;
    };
    expect(await hear({ workload: 'web-worker', pod: null })).toBe(
      '[web-worker] serving requests\n',
    );
    expect(await hear({ workload: null, pod: 'web-k2vm' })).toBe('[web-k2vm] serving requests\n');
    expect(await hear({ workload: null, pod: null })).toBe('[web] serving requests\n');
  });

  test('tail 0 finishes empty: ran with zero counts, never the refusal shape', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const opId = await api.opStartAppLogs({
      target: 'prod-eu',
      registration: 'web-prod',
      workload: null,
      pod: null,
      follow: false,
      tail: 0,
      container: null,
    });
    const { replay, outcome } = await finishedOf(opId);
    expect(replay.some((event) => event.kind === 'output')).toBe(false);
    if (outcome.status !== 'completed')
      throw new Error(`the read failed: ${JSON.stringify(outcome)}`);
    expect(outcome.result).toEqual({
      logs: 'ran',
      namespace: 'web',
      workloads: ['web', 'web-worker'],
      end: {
        end: 'exited',
        exit: 0,
        counts: { stdoutEvents: 0, stderrEvents: 0, stdoutBytes: 0, stderrBytes: 0 },
      },
    });
  });

  test('a follow sends its event and stays running until op_cancel, with no timer of its own', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const heard: OpEvent[] = [];
    const opId = await api.opStartAppLogs({
      target: 'prod-eu',
      registration: 'web-prod',
      workload: null,
      pod: null,
      follow: true,
      tail: -1,
      container: null,
    });
    const subscribed = await api.opSubscribe(
      opId,
      new Channel<OpEvent>((event) => heard.push(event)),
    );
    // The launch tick may land before or after the subscription: the streamed
    // events are read wherever they are — the replay and the live channel alike.
    const events = () => [...subscribed.replay, ...heard];
    await until('the follow streams', () => events().some((event) => event.kind === 'output'));
    expect(events().some((event) => event.kind === 'finished')).toBe(false);
    expect((await api.opList()).find((s) => s.opId === opId)?.state).toBe('running');
    await api.opCancel(opId);
    await until('the follow ends cancelled', () =>
      events().some((event) => event.kind === 'finished'),
    );
    expect(events().map((event) => event.kind)).toEqual(['output', 'output', 'finished']);
    expect((await api.opList()).find((s) => s.opId === opId)?.state).toBe('cancelled');
  });

  test("a lock stops the held follow the way Rust's hook cancels every read", async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const heard: OpEvent[] = [];
    const opId = await api.opStartAppLogs({
      target: 'prod-eu',
      registration: 'web-prod',
      workload: null,
      pod: null,
      follow: true,
      tail: -1,
      container: null,
    });
    const subscribed = await api.opSubscribe(
      opId,
      new Channel<OpEvent>((event) => heard.push(event)),
    );
    // The launch tick may land before the subscription: the streamed events are
    // read wherever they are — the replay and the live channel alike.
    await until('the follow streams', () =>
      [...subscribed.replay, ...heard].some((event) => event.kind === 'output'),
    );
    await api.lockNow();
    // The lock cancels the held read synchronously and drops the subscribers —
    // `op_list` and `op_subscribe` themselves refuse while locked, so the page
    // sees the end only after the unlock: the replay carries the cancelled end.
    expect((await api.lockStatus()).locked).toBe(true);
    await api.unlock();
    expect((await api.opList()).find((s) => s.opId === opId)?.state).toBe('cancelled');
    const late = await api.opSubscribe(opId, new Channel<OpEvent>());
    expect(late.replay.at(-1)).toMatchObject({
      kind: 'finished',
      outcome: { status: 'cancelled', cleaned: [], left: [] },
    });
    expect((await api.opList()).find((s) => s.opId === opId)?.state).toBe('cancelled');
  });

  test('an unknown registration is the completed typed refusal, no events and no child', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const opId = await api.opStartAppLogs({
      target: 'prod-eu',
      registration: 'ghost-app',
      workload: null,
      pod: null,
      follow: false,
      tail: -1,
      container: null,
    });
    const { replay, outcome } = await finishedOf(opId);
    expect(replay.every((event) => event.kind !== 'output')).toBe(true);
    if (outcome.status !== 'completed')
      throw new Error(`the read failed: ${JSON.stringify(outcome)}`);
    expect(outcome.result).toEqual({ logs: 'refused', why: { why: 'missing' } });
  });

  test('a malformed start is refused as its arguments are, before any operation', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const before = (await api.opList()).length;
    await expect(
      api.opStartAppLogs({
        target: 'prod-eu',
        registration: 'web-prod',
        workload: null,
        pod: null,
        follow: 'yes' as unknown as boolean,
        tail: -1,
        container: null,
      }),
    ).rejects.toMatchObject({
      error: { code: null, message: 'invalid args "follow": a boolean is required' },
    });
    expect((await api.opList()).length).toBe(before);
  });

  test('a target the store does not hold answers an OpId and fails with its own verdict', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const opId = await api.opStartAppLogs({
      target: 'ghost',
      registration: 'web-prod',
      workload: null,
      pod: null,
      follow: false,
      tail: -1,
      container: null,
    });
    expect(Number.isSafeInteger(opId)).toBe(true);
    const row = await untilEnded(opId);
    expect(row.state).toBe('failed');
    const { replay } = await api.opSubscribe(opId, new Channel<OpEvent>());
    const failed = replay.find((event) => event.kind === 'failed');
    if (failed?.kind !== 'failed') throw new Error('no failed event');
    expect(failed.error.code).toBe('apprafter::target::not_found');
  });
});

// The D.6 app-open operation (WI-1070), over the existing operation lifecycle:
// the healthy forward streams one line and the typed `ready` fact and STAYS
// RUNNING until `op_cancel` or a lock ends it cancelled; the browser choice is
// only traced, never opened; and every conditional refusal is the completed
// typed answer — `missing`, `no_workloads`, `choose_workload`,
// `unknown_workload`, `local_port_zero` and `unhealthy` (with the fresh facts
// the caller acknowledges back to reach the real forward).
describe('the application open operation', () => {
  /** The typed finished outcome of operation `opId`, narrowed once. */
  const finishedOf = async (opId: number) => {
    const row = await untilEnded(opId);
    expect(row.state).toBe('finished');
    const { replay } = await api.opSubscribe(opId, new Channel<OpEvent>());
    const finished = replay.find((event) => event.kind === 'finished');
    if (finished?.kind !== 'finished')
      throw new Error(`no finished event: ${JSON.stringify(replay)}`);
    return { replay, outcome: finished.outcome };
  };

  const startOpen = (args: Partial<Parameters<typeof api.opStartAppOpen>[0]> = {}) =>
    api.opStartAppOpen({
      target: 'prod-eu',
      registration: 'web-prod',
      workload: 'web',
      containerPort: null,
      localPort: null,
      ack: null,
      openBrowser: false,
      ...args,
    });

  test('the healthy forward streams one line and its typed ready fact and stays running', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const heard: OpEvent[] = [];
    const opId = await startOpen({ openBrowser: true });
    const subscribed = await api.opSubscribe(
      opId,
      new Channel<OpEvent>((event) => heard.push(event)),
    );
    const events = () => [...subscribed.replay, ...heard];
    await until('the forward readies', () => events().some((event) => event.kind === 'ready'));
    // The typed fact whole — and no URL anywhere in anything the mock sent.
    const fact = events().find((event) => event.kind === 'ready');
    if (fact?.kind !== 'ready') throw new Error('no ready event');
    expect(fact.forward).toEqual({
      localPort: 8080,
      namespace: 'web',
      service: 'web',
      workload: 'web',
      containerPort: 80,
    });
    expect(JSON.stringify(events())).not.toContain('http://');
    // Held: no self-end exists; the browser choice rode the trace, opened nothing.
    expect(events().some((event) => event.kind === 'finished')).toBe(false);
    expect(mockD5State().trace).toContainEqual({
      kind: 'app-open-browser',
      id: String(opId),
    });
    await api.opCancel(opId);
    await until('the forward ends cancelled', () =>
      events().some((event) => event.kind === 'finished'),
    );
    expect(events().at(-1)).toMatchObject({ kind: 'finished', outcome: { status: 'cancelled' } });
  });

  test('a lock ends the held forward cancelled, the replay carrying the end', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const heard: OpEvent[] = [];
    const opId = await startOpen();
    const subscribed = await api.opSubscribe(
      opId,
      new Channel<OpEvent>((event) => heard.push(event)),
    );
    const events = () => [...subscribed.replay, ...heard];
    await until('the forward readies', () => events().some((event) => event.kind === 'ready'));
    await api.lockNow();
    expect((await api.lockStatus()).locked).toBe(true);
    await api.unlock();
    expect((await api.opList()).find((s) => s.opId === opId)?.state).toBe('cancelled');
    const late = await api.opSubscribe(opId, new Channel<OpEvent>());
    expect(late.replay.at(-1)).toMatchObject({
      kind: 'finished',
      outcome: { status: 'cancelled', cleaned: [], left: [] },
    });
  });

  test.each([
    [
      'a missing registration is the completed typed refusal',
      { registration: 'ghost-app' },
      { open: 'refused', why: { why: 'missing' } },
    ],
    [
      'the unlabelled registration is the typed no_workloads refusal',
      { registration: 'docs-prod' },
      { open: 'refused', why: { why: 'no_workloads' } },
    ],
    [
      'a bundle with no pick is the typed choose_workload refusal',
      { workload: null },
      { open: 'refused', why: { why: 'choose_workload', available: ['web', 'web-worker'] } },
    ],
    [
      'a mistyped pick is the typed unknown_workload refusal',
      { workload: 'webservice' },
      {
        open: 'refused',
        why: { why: 'unknown_workload', asked: 'webservice', available: ['web', 'web-worker'] },
      },
    ],
    [
      'localPort 0 is the typed local_port_zero refusal',
      { localPort: 0 },
      { open: 'refused', why: { why: 'local_port_zero' } },
    ],
  ])('%s', async (_name, args, expected) => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const opId = await startOpen(args);
    const { replay, outcome } = await finishedOf(opId);
    expect(replay.some((event) => event.kind === 'ready')).toBe(false);
    if (outcome.status !== 'completed')
      throw new Error(`the open failed: ${JSON.stringify(outcome)}`);
    expect(outcome.result).toEqual(expected);
  });

  test('the api registration refuses unhealthy with fresh facts, and the exact ack reaches the forward', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const refused = await startOpen({ registration: 'api-prod', workload: 'api' });
    const first = await finishedOf(refused);
    if (first.outcome.status !== 'completed')
      throw new Error(`the open failed: ${JSON.stringify(first.outcome)}`);
    expect(first.outcome.result).toEqual({
      open: 'refused',
      why: { why: 'unhealthy', sync: 'Synced', health: 'Degraded' },
    });
    expect(first.replay.some((event) => event.kind === 'ready')).toBe(false);
    // The health gate precedes the workload decision: even an unknown pick
    // answers the fresh unhealthy facts first.
    const gated = await startOpen({ registration: 'api-prod', workload: 'ghost-api' });
    const second = await finishedOf(gated);
    if (second.outcome.status !== 'completed')
      throw new Error(`the open failed: ${JSON.stringify(second.outcome)}`);
    expect(second.outcome.result).toEqual({
      open: 'refused',
      why: { why: 'unhealthy', sync: 'Synced', health: 'Degraded' },
    });
    // The re-ask carries the facts the screen showed: the forward runs.
    const opId = await startOpen({
      registration: 'api-prod',
      workload: 'api',
      ack: { sync: 'Synced', health: 'Degraded' },
    });
    const heard: OpEvent[] = [];
    const subscribed = await api.opSubscribe(
      opId,
      new Channel<OpEvent>((event) => heard.push(event)),
    );
    await until('the acked forward readies', () =>
      [...subscribed.replay, ...heard].some((event) => event.kind === 'ready'),
    );
    await api.opCancel(opId);
  });

  test('a malformed start is refused as its arguments are, before any operation', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const before = (await api.opList()).length;
    await expect(startOpen({ openBrowser: 'yes' as unknown as boolean })).rejects.toMatchObject({
      error: { code: null, message: 'invalid args "openBrowser": a boolean is required' },
    });
    await expect(startOpen({ localPort: 80800 })).rejects.toMatchObject({
      error: { code: null, message: 'invalid args "localPort": a port or null is required' },
    });
    expect((await api.opList()).length).toBe(before);
  });

  test('a target the store does not hold answers an OpId and fails with its own verdict', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const opId = await startOpen({ target: 'ghost' });
    expect(Number.isSafeInteger(opId)).toBe(true);
    const row = await untilEnded(opId);
    expect(row.state).toBe('failed');
    const { replay } = await api.opSubscribe(opId, new Channel<OpEvent>());
    const failed = replay.find((event) => event.kind === 'failed');
    if (failed?.kind !== 'failed') throw new Error('no failed event');
    expect(failed.error.code).toBe('apprafter::target::not_found');
  });
});

describe('the application add prepare (D.6, WI-1085)', () => {
  /** The full form, as the api sends it: `{ args: … }`, the exact editable set. */
  const startAdd = async (
    overrides: Partial<Parameters<typeof api.opStartAppAddPrepare>[0]> = {},
  ) =>
    api.opStartAppAddPrepare({
      target: 'prod-eu',
      // The already-normalised remote (the shared canonicalisation's product);
      // a raw scp spelling is the page's word and Rust's gate answers it — the
      // mock never re-implements that gate.
      repoUrl: 'https://git.example.com/org/web.git',
      revision: 'main',
      directory: 'apps/web',
      logicalName: 'web',
      project: 'apps',
      namespace: 'web-prod-ns',
      env: 'prod',
      gate: 'present',
      skipGitCheck: false,
      ...overrides,
    });

  /** The typed finished outcome of operation `opId`, narrowed once. */
  const finishedOf = async (opId: number) => {
    const row = await untilEnded(opId);
    expect(row.state).toBe('finished');
    const { replay } = await api.opSubscribe(opId, new Channel<OpEvent>());
    const finished = replay.find((event) => event.kind === 'finished');
    if (finished?.kind !== 'finished')
      throw new Error(`no finished event: ${JSON.stringify(replay)}`);
    return { replay, outcome: finished.outcome };
  };

  test('the typed ready answer holds a REAL plan the engine executes once, answering created', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const opId = await startAdd();
    expect(Number.isSafeInteger(opId)).toBe(true);
    const { outcome } = await finishedOf(opId);
    if (outcome.status !== 'completed')
      throw new Error(`the prepare failed: ${JSON.stringify(outcome)}`);
    const prepared = outcome.result as {
      prepare: string;
      plan: {
        opId: number;
        class: string;
        title: string;
        target: string;
        gesture: string;
        changes: { detail: string | null }[];
      };
    };
    expect(prepared.prepare).toBe('ready');
    // The review is the derived identity — never a page-supplied name — over
    // the exact selected target, with the reachability choice carried.
    expect(prepared.plan.class).toBe('bounded');
    expect(prepared.plan.title).toBe("Register Argo CD Application 'web-prod'");
    expect(prepared.plan.target).toBe('prod-eu');
    expect(prepared.plan.gesture).toBe('none');
    const details = prepared.plan.changes.map((row) => row.detail);
    expect(details).toContain('repository: git.example.com/org/web');
    expect(details).toContain('path: apps/web');
    expect(details).toContain('environment: prod');
    // The held id is a REAL plan in the same engine: it answers its own OpId.
    const held = prepared.plan.opId;
    expect(held).not.toBe(opId);
    // op_execute runs it ONCE and answers the typed created — the derived name.
    const subscription = await api.opExecute(held, new Channel<OpEvent>());
    expect(Number.isSafeInteger(subscription)).toBe(true);
    const { outcome: ran } = await finishedOf(held);
    if (ran.status !== 'completed') throw new Error(`the run failed: ${JSON.stringify(ran)}`);
    expect(ran.result).toEqual({ applied: 'created', name: 'web-prod' });
    // One dispatch: the plan is spent; the second execute is plan_not_found.
    await expect(api.opExecute(held, new Channel<OpEvent>())).rejects.toMatchObject({
      error: { code: 'apprafter::desktop::plan_not_found' },
    });
  });

  test('an omitted skipGitCheck prepares like an explicit false: the default is the normal pre-flight choice', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    // The wire may omit the choice; the shape stays the command's.
    const form: Record<string, unknown> = {
      target: 'prod-eu',
      repoUrl: 'https://git.example.com/org/web',
      revision: 'main',
      directory: 'apps/web',
      logicalName: 'web',
      project: 'apps',
      namespace: 'web-prod-ns',
      env: null,
      gate: 'present',
      // skipGitCheck deliberately omitted.
    };
    const opId = await api.opStartAppAddPrepare(
      form as Parameters<typeof api.opStartAppAddPrepare>[0],
    );
    const { outcome } = await finishedOf(opId);
    if (outcome.status !== 'completed')
      throw new Error(`the prepare failed: ${JSON.stringify(outcome)}`);
    const prepared = outcome.result as { prepare: string; plan: { title: string } };
    expect(prepared.prepare).toBe('ready');
    // No environment, no suffix: the derived identity is the logical name.
    expect(prepared.plan.title).toBe("Register Argo CD Application 'web'");
  });

  test('a requested check on a non-HTTPS remote answers probe_unavailable and holds nothing', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    // The genuine scp alias, the check asked for (the default): the typed
    // refusal, the login cut, nothing held, nothing read.
    const opId = await startAdd({ repoUrl: 'bob@git.example.com:org/web.git' });
    const { outcome } = await finishedOf(opId);
    if (outcome.status !== 'completed')
      throw new Error(`the prepare failed: ${JSON.stringify(outcome)}`);
    expect(outcome.result).toEqual({
      prepare: 'probe_unavailable',
      why: 'unsafe_form',
      repo: 'git.example.com:org/web',
    });
    // Only an explicit skip proceeds past the gate on this remote.
    const skipped = await startAdd({
      repoUrl: 'bob@git.example.com:org/web.git',
      skipGitCheck: true,
    });
    const ran = await finishedOf(skipped);
    if (ran.outcome.status !== 'completed')
      throw new Error(`the prepare failed: ${JSON.stringify(ran.outcome)}`);
    const ready = ran.outcome.result as { prepare: string; plan: { title: string } };
    expect(ready.prepare).toBe('ready');
    expect(ready.plan.title).toBe("Register Argo CD Application 'web-prod'");
  });

  test('a target the store does not hold answers an OpId and fails with its own verdict', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const opId = await startAdd({ target: 'ghost' });
    const row = await untilEnded(opId);
    expect(row.state).toBe('failed');
    const { replay } = await api.opSubscribe(opId, new Channel<OpEvent>());
    const failed = replay.find((event) => event.kind === 'failed');
    if (failed?.kind !== 'failed') throw new Error('no failed event');
    expect(failed.error.code).toBe('apprafter::target::not_found');
    // Nothing was held behind a refused start.
    await expect(api.opExecute(9999, new Channel<OpEvent>())).rejects.toMatchObject({
      error: { code: 'apprafter::desktop::plan_not_found' },
    });
  });

  test('a mistyped form is refused as its arguments and starts nothing', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const before = (await api.opList()).length;
    const malformed = [
      // No form object at all.
      {},
      // The gate is the closed pair, never a string.
      {
        args: {
          target: 'prod-eu',
          repoUrl: 'https://git.example.com/org/web',
          revision: 'main',
          directory: 'apps/web',
          logicalName: 'web',
          project: 'apps',
          namespace: 'web-prod-ns',
          env: null,
          gate: 'strict',
        },
      },
      // The reachability choice is a boolean, never a string.
      {
        args: {
          target: 'prod-eu',
          repoUrl: 'https://git.example.com/org/web',
          revision: 'main',
          directory: 'apps/web',
          logicalName: 'web',
          project: 'apps',
          namespace: 'web-prod-ns',
          env: null,
          gate: 'present',
          skipGitCheck: 'yes',
        },
      },
    ] as unknown as Parameters<typeof api.opStartAppAddPrepare>[0][];
    for (const form of malformed) {
      await expect(api.opStartAppAddPrepare(form)).rejects.toMatchObject({
        error: { code: null },
      });
    }
    expect((await api.opList()).length).toBe(before);
  });

  test('a discarded held review is gone: confirm cannot create behind a dismiss', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const opId = await startAdd();
    const { outcome } = await finishedOf(opId);
    if (outcome.status !== 'completed')
      throw new Error(`the prepare failed: ${JSON.stringify(outcome)}`);
    const prepared = outcome.result as { prepare: string; plan: { opId: number } };
    await api.opDiscard(prepared.plan.opId);
    await expect(api.opExecute(prepared.plan.opId, new Channel<OpEvent>())).rejects.toMatchObject({
      error: { code: 'apprafter::desktop::plan_not_found' },
    });
  });
});

describe('the application remove prepare (D.6, WI-1099)', () => {
  /** The full form, as the api sends it: `{ args: … }`, the exact four choices. */
  const startRemove = async (
    overrides: Partial<Parameters<typeof api.opStartAppRemovePrepare>[0]> = {},
  ) =>
    api.opStartAppRemovePrepare({
      target: 'prod-eu',
      registration: 'web-prod',
      scope: 'this_registration',
      keepData: false,
      ...overrides,
    });

  /** The typed finished outcome of operation `opId`, narrowed once. */
  const finishedOf = async (opId: number) => {
    const row = await untilEnded(opId);
    expect(row.state).toBe('finished');
    const { replay } = await api.opSubscribe(opId, new Channel<OpEvent>());
    const finished = replay.find((event) => event.kind === 'finished');
    if (finished?.kind !== 'finished')
      throw new Error(`no finished event: ${JSON.stringify(replay)}`);
    return { replay, outcome: finished.outcome };
  };

  /** The held destructive plan off a ready answer. */
  const readyPlan = async (): Promise<{
    opId: number;
    class: string;
    title: string;
    target: string;
    gesture: string;
    changes: { kind: string; object: string; action: string; detail: string | null }[];
  }> => {
    const opId = await startRemove();
    const { outcome } = await finishedOf(opId);
    if (outcome.status !== 'completed')
      throw new Error(`the prepare failed: ${JSON.stringify(outcome)}`);
    const prepared = outcome.result as {
      prepare: string;
      plan?: {
        opId: number;
        class: string;
        title: string;
        target: string;
        gesture: string;
        changes: { kind: string; object: string; action: string; detail: string | null }[];
      };
    };
    expect(prepared.prepare).toBe('ready');
    return prepared.plan as {
      opId: number;
      class: string;
      title: string;
      target: string;
      gesture: string;
      changes: { kind: string; object: string; action: string; detail: string | null }[];
    };
  };

  test('the ready answer holds a REAL destructive plan the engine runs once behind the gesture, answering typed receipts', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const plan = await readyPlan();
    // The review is the DESTRUCTIVE review of the selected row over the
    // exact target, the gesture the OS's: confirm runs it, nothing else.
    expect(plan.class).toBe('destructive');
    expect(plan.title).toBe("Remove Argo CD Application 'web-prod'");
    expect(plan.target).toBe('prod-eu');
    expect(plan.gesture).toBe('os');
    expect(plan.changes.map((row) => row.kind)).toEqual([
      'ArgoApplication',
      'DataAtRisk',
      'SyncedResources',
    ]);
    expect(plan.changes[0]?.object).toBe('web-prod');
    expect(plan.changes[2]?.action).toBe('delete');
    // The gesture asked and answered: the run answers the typed applied
    // receipts — an ACCEPTED REQUEST, never a claimed disappearance.
    const subscription = await api.opExecute(plan.opId, new Channel<OpEvent>());
    expect(Number.isSafeInteger(subscription)).toBe(true);
    const { outcome: ran } = await finishedOf(plan.opId);
    if (ran.status !== 'completed') throw new Error(`the run failed: ${JSON.stringify(ran)}`);
    expect(ran.result).toEqual({
      removed: 'applied',
      receipts: [{ registration: 'web-prod', finalizers: null, delete: { outcome: 'requested' } }],
    });
    // One shot: the plan is spent; the second execute is plan_not_found.
    await expect(api.opExecute(plan.opId, new Channel<OpEvent>())).rejects.toMatchObject({
      error: { code: 'apprafter::desktop::plan_not_found' },
    });
  });

  test('keepData is an explicit choice: the retention review carries no data row and keeps the synced resources', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const opId = await startRemove({ keepData: true });
    const { outcome } = await finishedOf(opId);
    if (outcome.status !== 'completed')
      throw new Error(`the prepare failed: ${JSON.stringify(outcome)}`);
    const prepared = outcome.result as {
      prepare: string;
      plan: { title: string; changes: { kind: string; action: string }[] };
    };
    expect(prepared.plan.title).toBe("Remove Argo CD Application 'web-prod'");
    expect(prepared.plan.changes.map((row) => row.kind)).toEqual([
      'ArgoApplication',
      'SyncedResources',
    ]);
    expect(prepared.plan.changes[1]?.action).toBe('keep');
  });

  test('the group scope derives from the ROW: the label’s whole demo answer, reviewed as one', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const opId = await startRemove({ scope: 'logical_group' });
    const { outcome } = await finishedOf(opId);
    if (outcome.status !== 'completed')
      throw new Error(`the prepare failed: ${JSON.stringify(outcome)}`);
    const prepared = outcome.result as {
      prepare: string;
      plan: { title: string; changes: { kind: string; object: string }[] };
    };
    // The demo's `web` group is the label's whole membership: the prod row and its
    // staging sibling (WI-1161's multi-env demo). The review lists every member's Argo
    // Application, then every member's data consequence, then the selected row's
    // cascading cleanup.
    expect(prepared.plan.title).toBe("Remove application 'web' (2 registrations)");
    expect(prepared.plan.changes.map((row) => row.object)).toEqual([
      'web-prod',
      'web-staging',
      'web-prod',
      'web-staging',
      'web-prod',
    ]);
  });

  test('a declined gesture mutates nothing: the confirm is refused and the run never starts', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const plan = await readyPlan();
    // The mock's gesture on this route refuses a password answer: the
    // execute rejects, nothing ran, and the plan waits — the next explicit
    // confirm runs once, never twice.
    await expect(api.opExecute(plan.opId, new Channel<OpEvent>(), 'guess')).rejects.toMatchObject({
      error: { code: 'apprafter::desktop::auth_unavailable' },
    });
    const subscription = await api.opExecute(plan.opId, new Channel<OpEvent>());
    expect(Number.isSafeInteger(subscription)).toBe(true);
    const { outcome: ran } = await finishedOf(plan.opId);
    if (ran.status !== 'completed') throw new Error(`the run failed: ${JSON.stringify(ran)}`);
    expect((ran.result as { removed: string }).removed).toBe('applied');
    await expect(api.opExecute(plan.opId, new Channel<OpEvent>())).rejects.toMatchObject({
      error: { code: 'apprafter::desktop::plan_not_found' },
    });
  });

  test('discard, cancel and a typed refusal hold nothing runnable', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    // Dismissed: the confirm cannot run behind a dismiss.
    const plan = await readyPlan();
    await api.opDiscard(plan.opId);
    await expect(api.opExecute(plan.opId, new Channel<OpEvent>())).rejects.toMatchObject({
      error: { code: 'apprafter::desktop::plan_not_found' },
    });
    // Cancelled: the owner said no.
    const cancelled = await readyPlan();
    await api.opCancel(cancelled.opId);
    await expect(api.opExecute(cancelled.opId, new Channel<OpEvent>())).rejects.toMatchObject({
      error: { code: 'apprafter::desktop::plan_not_found' },
    });
    // A registration the demo table does not hold: the typed refusal, and
    // no plan exists to execute.
    const missing = await startRemove({ registration: 'ghost-app' });
    const { outcome } = await finishedOf(missing);
    if (outcome.status !== 'completed')
      throw new Error(`the prepare failed: ${JSON.stringify(outcome)}`);
    expect(outcome.result).toEqual({
      prepare: 'refused',
      why: { why: 'missing', selected: 'ghost-app' },
    });
    // The unlabelled registration has no derivable group.
    const unlabelled = await startRemove({ registration: 'docs-prod', scope: 'logical_group' });
    const ended = await finishedOf(unlabelled);
    if (ended.outcome.status !== 'completed')
      throw new Error(`the prepare failed: ${JSON.stringify(ended.outcome)}`);
    expect(ended.outcome.result).toEqual({
      prepare: 'refused',
      why: { why: 'unaddressable_group', selected: 'docs-prod' },
    });
  });

  test('a target the store does not hold answers an OpId and fails with its own verdict', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const opId = await startRemove({ target: 'ghost' });
    const row = await untilEnded(opId);
    expect(row.state).toBe('failed');
    const { replay } = await api.opSubscribe(opId, new Channel<OpEvent>());
    const failed = replay.find((event) => event.kind === 'failed');
    if (failed?.kind !== 'failed') throw new Error('no failed event');
    expect(failed.error.code).toBe('apprafter::target::not_found');
  });

  test('a mistyped form is refused as its arguments and starts nothing', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const before = (await api.opList()).length;
    const malformed = [
      // No form object at all.
      {},
      // The retention choice is REQUIRED — an omitted keepData is never a
      // silent cascade.
      { args: { target: 'prod-eu', registration: 'web-prod', scope: 'this_registration' } },
      // The scope is the closed pair, never a string.
      {
        args: {
          target: 'prod-eu',
          registration: 'web-prod',
          scope: 'everything',
          keepData: false,
        },
      },
      // Unknown fields are refused: no member array rides this wire.
      {
        args: {
          target: 'prod-eu',
          registration: 'web-prod',
          scope: 'this_registration',
          keepData: false,
          registrations: [{ name: 'x' }],
        },
      },
    ] as unknown as Parameters<typeof api.opStartAppRemovePrepare>[0][];
    for (const form of malformed) {
      await expect(api.opStartAppRemovePrepare(form)).rejects.toMatchObject({
        error: { code: null },
      });
    }
    expect((await api.opList()).length).toBe(before);
  });
});

describe('the application restart prepare (D.6, WI-1110)', () => {
  /** The full form, as the api sends it: `{ args: … }`, the exact three choices. */
  const startRestart = async (
    overrides: Partial<Parameters<typeof api.opStartAppRestartPrepare>[0]> = {},
  ) =>
    api.opStartAppRestartPrepare({
      target: 'prod-eu',
      registration: 'web-prod',
      scope: { scope: 'one', workload: 'web' },
      ...overrides,
    });

  /** The typed finished outcome of operation `opId`, narrowed once. */
  const finishedOf = async (opId: number) => {
    const row = await untilEnded(opId);
    expect(row.state).toBe('finished');
    const { replay } = await api.opSubscribe(opId, new Channel<OpEvent>());
    const finished = replay.find((event) => event.kind === 'finished');
    if (finished?.kind !== 'finished')
      throw new Error(`no finished event: ${JSON.stringify(replay)}`);
    return { replay, outcome: finished.outcome };
  };

  /** The held bounded plan off a ready answer. */
  const readyPlan = async (
    overrides: Partial<Parameters<typeof api.opStartAppRestartPrepare>[0]> = {},
  ): Promise<{
    opId: number;
    class: string;
    title: string;
    target: string;
    gesture: string;
    changes: { kind: string; object: string; action: string; detail: string | null }[];
  }> => {
    const opId = await startRestart(overrides);
    const { outcome } = await finishedOf(opId);
    if (outcome.status !== 'completed')
      throw new Error(`the prepare failed: ${JSON.stringify(outcome)}`);
    const prepared = outcome.result as {
      prepare: string;
      plan?: {
        opId: number;
        class: string;
        title: string;
        target: string;
        gesture: string;
        changes: { kind: string; object: string; action: string; detail: string | null }[];
      };
    };
    expect(prepared.prepare).toBe('ready');
    return prepared.plan as {
      opId: number;
      class: string;
      title: string;
      target: string;
      gesture: string;
      changes: { kind: string; object: string; action: string; detail: string | null }[];
    };
  };

  test('a ready ONE holds a REAL bounded plan the engine runs once with NO gesture, answering typed requested/recorded facts', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const plan = await readyPlan();
    // The review is the BOUNDED review of the selected workload over the
    // exact target: no destructive gesture — confirming it runs it.
    expect(plan.class).toBe('bounded');
    expect(plan.title).toBe("Restart application 'web-prod'");
    expect(plan.target).toBe('prod-eu');
    expect(plan.gesture).toBe('none');
    // One roll row and one record row for the one selected workload, the
    // demo's own facts, nothing more.
    expect(plan.changes.map((row) => row.kind)).toEqual(['Deployment', 'Application']);
    expect(plan.changes.map((row) => row.object)).toEqual(['web', 'web']);
    expect(plan.changes.map((row) => row.action)).toEqual(['update', 'update']);
    expect(plan.changes[0]?.detail).toContain('namespace web');
    expect(plan.changes[1]?.detail).toContain('apprafter.io/restarted-at');
    // No gesture is asked: the plain execute runs it ONCE, answering the
    // typed applied facts — an ACCEPTED REQUEST and a RECORDED record, the
    // demo's own truthful answers, never a claim that the rollout completed.
    const subscription = await api.opExecute(plan.opId, new Channel<OpEvent>());
    expect(Number.isSafeInteger(subscription)).toBe(true);
    const { outcome: ran } = await finishedOf(plan.opId);
    if (ran.status !== 'completed') throw new Error(`the run failed: ${JSON.stringify(ran)}`);
    const applied = ran.result as {
      restarted: string;
      at: string;
      receipts: {
        workload: string;
        namespace: string;
        roll: { roll: string };
        record: { record: string };
      }[];
    };
    expect(applied.restarted).toBe('applied');
    expect(applied.at).toMatch(/^\d{4}-\d{2}-\d{2}T/);
    expect(applied.receipts).toEqual([
      {
        workload: 'web',
        namespace: 'web',
        roll: { roll: 'requested' },
        record: { record: 'recorded' },
      },
    ]);
    // One shot: the plan is spent; the second execute is plan_not_found.
    await expect(api.opExecute(plan.opId, new Channel<OpEvent>())).rejects.toMatchObject({
      error: { code: 'apprafter::desktop::plan_not_found' },
    });
  });

  test('EVERY covers the row’s whole tracked set, reviewed as one bounded plan', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const plan = await readyPlan({ scope: { scope: 'every' } });
    // The demo row's two tracked workloads, in list order, two rows each.
    expect(plan.title).toBe("Restart application 'web-prod' (2 workloads)");
    expect(plan.changes.map((row) => row.object)).toEqual([
      'web',
      'web',
      'web-worker',
      'web-worker',
    ]);
    const subscription = await api.opExecute(plan.opId, new Channel<OpEvent>());
    expect(Number.isSafeInteger(subscription)).toBe(true);
    const { outcome: ran } = await finishedOf(plan.opId);
    if (ran.status !== 'completed') throw new Error(`the run failed: ${JSON.stringify(ran)}`);
    const applied = ran.result as {
      restarted: string;
      receipts: {
        workload: string;
        namespace: string;
        roll: { roll: string };
        record: { record: string };
      }[];
    };
    expect(applied.restarted).toBe('applied');
    expect(applied.receipts).toEqual([
      {
        workload: 'web',
        namespace: 'web',
        roll: { roll: 'requested' },
        record: { record: 'recorded' },
      },
      {
        workload: 'web-worker',
        namespace: 'web',
        roll: { roll: 'requested' },
        record: { record: 'recorded' },
      },
    ]);
  });

  test('discard and cancel leave nothing runnable: the bounded confirm cannot run behind either', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    // Dismissed: the confirm cannot run behind a dismiss.
    const dismissed = await readyPlan();
    await api.opDiscard(dismissed.opId);
    await expect(api.opExecute(dismissed.opId, new Channel<OpEvent>())).rejects.toMatchObject({
      error: { code: 'apprafter::desktop::plan_not_found' },
    });
    // Cancelled: the owner said no.
    const cancelled = await readyPlan();
    await api.opCancel(cancelled.opId);
    await expect(api.opExecute(cancelled.opId, new Channel<OpEvent>())).rejects.toMatchObject({
      error: { code: 'apprafter::desktop::plan_not_found' },
    });
  });

  test('typed refusals hold nothing: missing, nothing synced, and an unknown workload naming the tracked set', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    // A registration the demo table does not hold: the typed refusal, and
    // no plan exists to execute.
    const missing = await startRestart({ registration: 'ghost-app' });
    const { outcome } = await finishedOf(missing);
    if (outcome.status !== 'completed')
      throw new Error(`the prepare failed: ${JSON.stringify(outcome)}`);
    expect(outcome.result).toEqual({
      prepare: 'refused',
      why: { why: 'missing', selected: 'ghost-app' },
    });
    // The unlabelled registration has nothing synced: no observed inventory.
    const unsynced = await startRestart({ registration: 'docs-prod', scope: { scope: 'every' } });
    const ended = await finishedOf(unsynced);
    if (ended.outcome.status !== 'completed')
      throw new Error(`the prepare failed: ${JSON.stringify(ended.outcome)}`);
    expect(ended.outcome.result).toEqual({
      prepare: 'refused',
      why: { why: 'no_observed_inventory', selected: 'docs-prod' },
    });
    // An explicit workload the row does not track: the typed refusal names
    // the row's actual workloads, never a guess past it.
    const unknown = await startRestart({ scope: { scope: 'one', workload: 'worker' } });
    const unknownEnded = await finishedOf(unknown);
    if (unknownEnded.outcome.status !== 'completed')
      throw new Error(`the prepare failed: ${JSON.stringify(unknownEnded.outcome)}`);
    expect(unknownEnded.outcome.result).toEqual({
      prepare: 'refused',
      why: { why: 'unknown_workload', asked: 'worker', available: ['web', 'web-worker'] },
    });
    const plan = await api.opList();
    expect(plan.every((row) => row.state !== 'running')).toBe(true);
  });

  test('a target the store does not hold answers an OpId and fails with its own verdict', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const opId = await startRestart({ target: 'ghost' });
    const row = await untilEnded(opId);
    expect(row.state).toBe('failed');
    const { replay } = await api.opSubscribe(opId, new Channel<OpEvent>());
    const failed = replay.find((event) => event.kind === 'failed');
    if (failed?.kind !== 'failed') throw new Error('no failed event');
    expect(failed.error.code).toBe('apprafter::target::not_found');
  });

  test('a mistyped form is refused as its arguments and starts nothing — the scope is never defaulted', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const before = (await api.opList()).length;
    const malformed = [
      // No form object at all.
      {},
      // The every-vs-one choice is REQUIRED — an omitted scope is never a
      // silent every-workload roll.
      { args: { target: 'prod-eu', registration: 'web-prod' } },
      // The scope tag is the closed pair, never a string.
      { args: { target: 'prod-eu', registration: 'web-prod', scope: 'everything' } },
      // `every` is EMPTY: a workload riding it is refused, so foreign data
      // cannot widen a restart.
      {
        args: {
          target: 'prod-eu',
          registration: 'web-prod',
          scope: { scope: 'every', workload: 'web' },
        },
      },
      // `one` requires exactly its workload.
      { args: { target: 'prod-eu', registration: 'web-prod', scope: { scope: 'one' } } },
      // Unknown fields are refused, on the form and on the scope variant.
      {
        args: {
          target: 'prod-eu',
          registration: 'web-prod',
          scope: { scope: 'one', workload: 'web', namespace: 'web' },
        },
      },
      {
        args: {
          target: 'prod-eu',
          registration: 'web-prod',
          workloads: ['web'],
          scope: { scope: 'every' },
        },
      },
    ] as unknown as Parameters<typeof api.opStartAppRestartPrepare>[0][];
    for (const form of malformed) {
      await expect(api.opStartAppRestartPrepare(form)).rejects.toMatchObject({
        error: { code: null },
      });
    }
    expect((await api.opList()).length).toBe(before);
  });
});

describe('the application rollback prepare (D.6, WI-1116)', () => {
  /** The full form, as the api sends it: `{ args: … }`, the exact four choices. */
  const startRollback = async (
    overrides: Partial<Parameters<typeof api.opStartAppRollbackPrepare>[0]> = {},
  ) =>
    api.opStartAppRollbackPrepare({
      target: 'prod-eu',
      registration: 'web-prod',
      scope: { scope: 'registration' },
      destination: { to: 'previous' },
      ...overrides,
    });

  /** The typed finished outcome of operation `opId`, narrowed once. */
  const finishedOf = async (opId: number) => {
    const row = await untilEnded(opId);
    expect(row.state).toBe('finished');
    const { replay } = await api.opSubscribe(opId, new Channel<OpEvent>());
    const finished = replay.find((event) => event.kind === 'finished');
    if (finished?.kind !== 'finished')
      throw new Error(`no finished event: ${JSON.stringify(replay)}`);
    return finished.outcome;
  };

  /** The prepared answer of a started prepare, narrowed once. */
  const preparedOf = async (
    overrides: Partial<Parameters<typeof api.opStartAppRollbackPrepare>[0]> = {},
  ) => {
    const opId = await startRollback(overrides);
    const outcome = await finishedOf(opId);
    if (outcome.status !== 'completed')
      throw new Error(`the prepare failed: ${JSON.stringify(outcome)}`);
    return outcome.result as {
      prepare: string;
      why?: Record<string, unknown>;
      plan?: {
        opId: number;
        class: string;
        title: string;
        target: string;
        gesture: string;
        changes: { kind: string; object: string; action: string; detail: string | null }[];
      };
    };
  };

  /** The held bounded plan off a ready answer. */
  const readyPlan = async (
    overrides: Partial<Parameters<typeof api.opStartAppRollbackPrepare>[0]> = {},
  ) => {
    const prepared = await preparedOf(overrides);
    expect(prepared.prepare).toBe('ready');
    return prepared.plan as {
      opId: number;
      class: string;
      title: string;
      target: string;
      gesture: string;
      changes: { kind: string; object: string; action: string; detail: string | null }[];
    };
  };

  test('a valid GIT request holds a REAL bounded plan the engine runs ONCE with NO gesture, answering the typed requested patch', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const plan = await readyPlan({ destination: { to: 'explicit', value: 'v1.2.2' } });
    expect(plan.class).toBe('bounded');
    expect(plan.title).toBe("Roll back application 'web-prod' to revision 'v1.2.2'");
    expect(plan.target).toBe('prod-eu');
    expect(plan.gesture).toBe('none');
    // The review: the registration's current → desired revision first, then
    // every workload KNOWN to move with it — the demo's own rows.
    expect(plan.changes.map((row) => row.kind)).toEqual([
      'ArgoApplication',
      'Application',
      'Application',
    ]);
    expect(plan.changes[0]?.object).toBe('web-prod');
    expect(plan.changes[0]?.detail).toContain('Git revision v1.2.3 → v1.2.2');
    expect(plan.changes.map((row) => row.object).slice(1)).toEqual(['web', 'web-worker']);
    // No gesture is asked: the plain execute runs it ONCE, answering the
    // typed receipt — the patch an ACCEPTED REQUEST, never a claim that
    // anything synced or any workload moved.
    const subscription = await api.opExecute(plan.opId, new Channel<OpEvent>());
    expect(Number.isSafeInteger(subscription)).toBe(true);
    const ran = await finishedOf(plan.opId);
    if (ran.status !== 'completed') throw new Error(`the run failed: ${JSON.stringify(ran)}`);
    expect(ran.result).toEqual({
      rollback: 'git_revision',
      application: 'web-prod',
      from: 'v1.2.3',
      to: 'v1.2.2',
      at: expect.stringMatching(/^\d{4}-\d{2}-\d{2}T/),
      patch: { patch: 'requested' },
    });
    // One shot: the plan is spent; the second execute is plan_not_found.
    await expect(api.opExecute(plan.opId, new Channel<OpEvent>())).rejects.toMatchObject({
      error: { code: 'apprafter::desktop::plan_not_found' },
    });
  });

  test("the registration's own previous answers a previous choice: the retained digest pins the workload", async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    // A registration-scoped previous: the demo history's own previous
    // revision, no caller value anywhere.
    const git = await readyPlan();
    expect(git.title).toBe("Roll back application 'web-prod' to revision 'v1.2.2'");
    // A workload-scoped previous: the retained digest WINS — a pin plan,
    // never a widened Git rollback.
    const pin = await readyPlan({ scope: { scope: 'workload', workload: 'web' } });
    expect(pin.title).toBe("Roll back workload 'web' of application 'web-prod' to a pinned digest");
    expect(pin.changes).toEqual([
      {
        kind: 'Application',
        object: 'web',
        action: 'update',
        detail:
          'namespace web — registry.example/web:1.4.0 → pinned registry.example/web@sha256:aaaa1111 — stops following its tag until Unpin',
      },
    ]);
    const subscription = await api.opExecute(pin.opId, new Channel<OpEvent>());
    expect(Number.isSafeInteger(subscription)).toBe(true);
    const ran = await finishedOf(pin.opId);
    if (ran.status !== 'completed') throw new Error(`the run failed: ${JSON.stringify(ran)}`);
    expect(ran.result).toEqual({
      rollback: 'image_pin',
      application: 'web-prod',
      workload: 'web',
      namespace: 'web',
      current: 'registry.example/web:1.4.0',
      reference: 'registry.example/web@sha256:aaaa1111',
      at: expect.stringMatching(/^\d{4}-\d{2}-\d{2}T/),
      pin: { pin: 'pinned' },
    });
  });

  test('a workload choice NEVER silently widens: no retained digest and an explicit revision are the typed widened refusals', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    // api-worker retains no digest: a bare previous falls through to the
    // previous GIT revision — refused, never a silent whole-bundle roll.
    const bare = await preparedOf({
      registration: 'api-prod',
      scope: { scope: 'workload', workload: 'api-worker' },
    });
    expect(bare).toEqual({
      prepare: 'refused',
      why: {
        why: 'widened_workload',
        cause: { fell_to: 'bare_fall_through' },
        asked: 'api-worker',
        revision: 'v1.9.9',
        application: 'api-prod',
        workloads: 3,
      },
    });
    // An explicit value that is not a digest resolves a GIT rollback —
    // the named workload would silently get the whole bundle: refused.
    const explicit = await preparedOf({
      scope: { scope: 'workload', workload: 'web' },
      destination: { to: 'explicit', value: 'v1.2.2' },
    });
    expect(explicit).toEqual({
      prepare: 'refused',
      why: {
        why: 'widened_workload',
        cause: { fell_to: 'explicit_revision', to: 'v1.2.2' },
        asked: 'web',
        revision: 'v1.2.2',
        application: 'web-prod',
        workloads: 2,
      },
    });
    const plan = await api.opList();
    expect(plan.every((row) => row.state !== 'running')).toBe(true);
  });

  test('typed refusals hold nothing: missing, nothing synced, no-op revision and digest, an unknown workload', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const missing = await preparedOf({ registration: 'ghost-app' });
    expect(missing).toEqual({
      prepare: 'refused',
      why: { why: 'missing', selected: 'ghost-app' },
    });
    const unsynced = await preparedOf({ registration: 'docs-prod' });
    expect(unsynced).toEqual({
      prepare: 'refused',
      why: { why: 'not_synced', selected: 'docs-prod', workload: null },
    });
    const noOpRevision = await preparedOf({ destination: { to: 'explicit', value: 'v1.2.3' } });
    expect(noOpRevision).toEqual({
      prepare: 'refused',
      why: {
        why: 'no_op_revision',
        application: 'web-prod',
        current: 'v1.2.3',
        target: 'v1.2.3',
      },
    });
    const noOpPin = await preparedOf({
      registration: 'api-prod',
      scope: { scope: 'workload', workload: 'api-cron' },
      destination: { to: 'explicit', value: 'sha256:dddd4444' },
    });
    expect(noOpPin).toEqual({
      prepare: 'refused',
      why: {
        why: 'no_op_pin',
        workload: 'api-cron',
        current: 'registry.example/api-cron@sha256:dddd4444',
      },
    });
    const unknown = await preparedOf({ scope: { scope: 'workload', workload: 'ghost' } });
    expect(unknown).toEqual({
      prepare: 'refused',
      why: { why: 'unknown_workload', asked: 'ghost', available: ['web', 'web-worker'] },
    });
    // An explicitly blank value stays the typed refusal — never re-read as
    // "previous".
    const blank = await preparedOf({ destination: { to: 'explicit', value: '   ' } });
    expect(blank).toEqual({ prepare: 'refused', why: { why: 'unusable_revision', to: '' } });
    const plan = await api.opList();
    expect(plan.every((row) => row.state !== 'running')).toBe(true);
  });

  test('discard and cancel leave nothing runnable — the bounded confirm cannot write behind either', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    // Dismissed: the confirm cannot run behind a dismiss.
    const dismissed = await readyPlan();
    await api.opDiscard(dismissed.opId);
    await expect(api.opExecute(dismissed.opId, new Channel<OpEvent>())).rejects.toMatchObject({
      error: { code: 'apprafter::desktop::plan_not_found' },
    });
    // Cancelled: the owner said no.
    const cancelled = await readyPlan({
      destination: { to: 'explicit', value: 'v1.2.2' },
    });
    await api.opCancel(cancelled.opId);
    await expect(api.opExecute(cancelled.opId, new Channel<OpEvent>())).rejects.toMatchObject({
      error: { code: 'apprafter::desktop::plan_not_found' },
    });
    const plan = await api.opList();
    expect(plan.every((row) => row.state !== 'running')).toBe(true);
  });

  test('a target the store does not hold answers an OpId and fails with its own verdict', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const opId = await startRollback({ target: 'ghost' });
    const row = await untilEnded(opId);
    expect(row.state).toBe('failed');
    const { replay } = await api.opSubscribe(opId, new Channel<OpEvent>());
    const failed = replay.find((event) => event.kind === 'failed');
    if (failed?.kind !== 'failed') throw new Error('no failed event');
    expect(failed.error.code).toBe('apprafter::target::not_found');
  });

  test('a mistyped form is refused as its arguments and starts nothing — closed modes, the old tag included', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const before = (await api.opList()).length;
    const malformed = [
      // No form object at all.
      {},
      // Both closed choices are REQUIRED — neither is ever defaulted.
      { args: { target: 'prod-eu', registration: 'web-prod', destination: { to: 'previous' } } },
      { args: { target: 'prod-eu', registration: 'web-prod', scope: { scope: 'registration' } } },
      // The scope tag is the closed pair — the restart wire's `every` is
      // not a rollback mode.
      {
        args: {
          target: 'prod-eu',
          registration: 'web-prod',
          scope: { scope: 'every' },
          destination: { to: 'previous' },
        },
      },
      // `registration` is EMPTY: a workload riding it is refused.
      {
        args: {
          target: 'prod-eu',
          registration: 'web-prod',
          scope: { scope: 'registration', workload: 'web' },
          destination: { to: 'previous' },
        },
      },
      // `workload` requires exactly its workload.
      {
        args: {
          target: 'prod-eu',
          registration: 'web-prod',
          scope: { scope: 'workload' },
          destination: { to: 'previous' },
        },
      },
      // The destination's INNER tag is exactly `to`: the property's own
      // name inside is the old alias and an unknown tag — refused like
      // any foreign data.
      {
        args: {
          target: 'prod-eu',
          registration: 'web-prod',
          scope: { scope: 'registration' },
          destination: { destination: 'previous' },
        },
      },
      // `to` is the closed pair — no other word exists.
      {
        args: {
          target: 'prod-eu',
          registration: 'web-prod',
          scope: { scope: 'registration' },
          destination: { to: 'before' },
        },
      },
      // `explicit` requires exactly its value.
      {
        args: {
          target: 'prod-eu',
          registration: 'web-prod',
          scope: { scope: 'registration' },
          destination: { to: 'explicit' },
        },
      },
      // Unknown fields are refused, on the form and inside each choice.
      {
        args: {
          target: 'prod-eu',
          registration: 'web-prod',
          scope: { scope: 'registration' },
          destination: { to: 'previous', value: 'v1' },
        },
      },
      {
        args: {
          target: 'prod-eu',
          registration: 'web-prod',
          scope: { scope: 'workload', workload: 'web', namespace: 'web' },
          destination: { to: 'previous' },
        },
      },
      {
        args: {
          target: 'prod-eu',
          registration: 'web-prod',
          workloads: ['web'],
          scope: { scope: 'registration' },
          destination: { to: 'previous' },
        },
      },
    ] as unknown as Parameters<typeof api.opStartAppRollbackPrepare>[0][];
    for (const form of malformed) {
      await expect(api.opStartAppRollbackPrepare(form)).rejects.toMatchObject({
        error: { code: null },
      });
    }
    expect((await api.opList()).length).toBe(before);
  });
});

describe('the application unpin prepare (D.6, WI-1123)', () => {
  /** The full form, as the api sends it: `{ args: … }`, the exact three choices. */
  const startUnpin = async (
    overrides: Partial<Parameters<typeof api.opStartAppUnpinPrepare>[0]> = {},
  ) =>
    api.opStartAppUnpinPrepare({
      target: 'prod-eu',
      registration: 'api-prod',
      workload: 'api',
      ...overrides,
    });

  /** The typed finished outcome of operation `opId`, narrowed once. */
  const finishedOf = async (opId: number) => {
    const row = await untilEnded(opId);
    expect(row.state).toBe('finished');
    const { replay } = await api.opSubscribe(opId, new Channel<OpEvent>());
    const finished = replay.find((event) => event.kind === 'finished');
    if (finished?.kind !== 'finished')
      throw new Error(`no finished event: ${JSON.stringify(replay)}`);
    return finished.outcome;
  };

  /** The prepared answer of a started prepare, narrowed once. */
  const preparedOf = async (
    overrides: Partial<Parameters<typeof api.opStartAppUnpinPrepare>[0]> = {},
  ) => {
    const opId = await startUnpin(overrides);
    const outcome = await finishedOf(opId);
    if (outcome.status !== 'completed')
      throw new Error(`the prepare failed: ${JSON.stringify(outcome)}`);
    return outcome.result as {
      prepare: string;
      workload?: string;
      namespace?: string;
      why?: Record<string, unknown>;
      plan?: {
        opId: number;
        class: string;
        title: string;
        target: string;
        gesture: string;
        changes: { kind: string; object: string; action: string; detail: string | null }[];
      };
    };
  };

  /** The held bounded plan off a ready answer. */
  const readyPlan = async (
    overrides: Partial<Parameters<typeof api.opStartAppUnpinPrepare>[0]> = {},
  ) => {
    const prepared = await preparedOf(overrides);
    expect(prepared.prepare).toBe('ready');
    return prepared.plan as {
      opId: number;
      class: string;
      title: string;
      target: string;
      gesture: string;
      changes: { kind: string; object: string; action: string; detail: string | null }[];
    };
  };

  /** The WI-1120 readback of the demo workload's CR facts. */
  const crFacts = async () => {
    const envelope = await api.appStatus(
      'prod-eu',
      'api-prod',
      'api',
      undefined,
      undefined,
      undefined,
      901,
    );
    const { report } = envelope;
    if (report?.registration !== 'found')
      throw new Error(`expected the found registration: ${JSON.stringify(report)}`);
    const selected = report.status.selected;
    if (selected.selected !== 'read') {
      throw new Error(`expected the workload read: ${JSON.stringify(selected)}`);
    }
    const cr = selected.detail.cr;
    if (cr.cr !== 'found') throw new Error(`expected the found CR: ${JSON.stringify(cr)}`);
    return cr;
  };

  test('a valid request holds a REAL bounded plan the engine runs ONCE with NO gesture, releasing the ONE demo pin — readback not_pinned beside the unchanged resolved image', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    // The demo's own pinned fact first: `api` holds its composed digest.
    const before = await crFacts();
    expect(before.pin).toEqual({
      pin: 'pinned',
      reference: 'ghcr.io/apprafter-demo/api@sha256:5f8a1c4e7b0d3f6a9c2e5b18d4f7a0c3e6b9d2f5',
    });
    const plan = await readyPlan();
    expect(plan.class).toBe('bounded');
    expect(plan.title).toBe("Un-pin workload 'api' of application 'api-prod'");
    expect(plan.target).toBe('prod-eu');
    expect(plan.gesture).toBe('none');
    // The review: ONE row — the actual pin and the tag it resumes
    // following, with the roll-forward warning named.
    expect(plan.changes).toEqual([
      {
        kind: 'Application',
        object: 'api',
        action: 'update',
        detail:
          'namespace api — held at ghcr.io/apprafter-demo/api@sha256:5f8a1c4e7b0d3f6a9c2e5b18d4f7a0c3e6b9d2f5; releases the pin to follow ghcr.io/apprafter-demo/api:live again — may roll forward to whatever that now points at, within one reconcile',
      },
    ]);
    // No gesture is asked: the plain execute runs it ONCE, answering the
    // typed receipt — the release an ACCEPTED REQUEST, never a claim that
    // the annotation disappeared or the images rolled forward.
    const subscription = await api.opExecute(plan.opId, new Channel<OpEvent>());
    expect(Number.isSafeInteger(subscription)).toBe(true);
    const ran = await finishedOf(plan.opId);
    if (ran.status !== 'completed') throw new Error(`the run failed: ${JSON.stringify(ran)}`);
    expect(ran.result).toEqual({
      unpin: 'released',
      application: 'api-prod',
      workload: 'api',
      namespace: 'api',
      release: { release: 'requested' },
    });
    // The readback: THIS workload's pin is the measured not-pinned, its
    // resolved image UNCHANGED — the operator reconciles afterwards.
    const after = await crFacts();
    expect(after.pin).toEqual({ pin: 'not_pinned' });
    expect(after.image).toEqual(before.image);
    // One shot: the plan is spent; the second execute is plan_not_found —
    // nothing further runs, nothing changes again.
    await expect(api.opExecute(plan.opId, new Channel<OpEvent>())).rejects.toMatchObject({
      error: { code: 'apprafter::desktop::plan_not_found' },
    });
    // The OTHER children were never touched: the measured-unpinned
    // `api-worker` keeps its own fact.
    const worker = await api.appStatus(
      'prod-eu',
      'api-prod',
      'api-worker',
      undefined,
      undefined,
      undefined,
      902,
    );
    const workerReport = foundReport(worker);
    if (workerReport.status.selected.selected !== 'read') {
      throw new Error(
        `expected the workload read: ${JSON.stringify(workerReport.status.selected)}`,
      );
    }
    expect(workerReport.status.selected.detail.cr).toEqual({
      cr: 'found',
      phase: 'Ready',
      pin: { pin: 'not_pinned' },
    });
  });

  test('a second prepared handle whose pin another confirmed run released answers the measured already_unpinned receipt, never a second release', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    // Two handles over the SAME pin: the first confirmed run releases it,
    // the second's run re-resolves the fact at its own door and answers
    // the honest no-op receipt — the generated UnpinExecuted, no `at`,
    // never a second "requested".
    const first = await readyPlan();
    const second = await readyPlan();
    await api.opExecute(first.opId, new Channel<OpEvent>());
    const ran = await finishedOf(first.opId);
    if (ran.status !== 'completed') throw new Error(`the run failed: ${JSON.stringify(ran)}`);
    expect(ran.result).toEqual({
      unpin: 'released',
      application: 'api-prod',
      workload: 'api',
      namespace: 'api',
      release: { release: 'requested' },
    });
    await api.opExecute(second.opId, new Channel<OpEvent>());
    const settled = await finishedOf(second.opId);
    if (settled.status !== 'completed')
      throw new Error(`the run failed: ${JSON.stringify(settled)}`);
    expect(settled.result).toEqual({
      unpin: 'already_unpinned',
      application: 'api-prod',
      workload: 'api',
      namespace: 'api',
    });
    const after = await crFacts();
    expect(after.pin).toEqual({ pin: 'not_pinned' });
    expect(after.image).toEqual({
      tag: 'ghcr.io/apprafter-demo/api:live',
      resolved: 'ghcr.io/apprafter-demo/api@sha256:5f8a1c4e7b0d3f6a9c2e5b18d4f7a0c3e6b9d2f5',
    });
  });

  test('the demo measured-unpinned workload answers already_unpinned — no handle, nothing runnable', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    // `api-worker` records the MEASURED not-pinned fact: the CR was read,
    // there is nothing to release, and NO plan exists — the answer holds
    // no plan to confirm, so no op id is ever runnable.
    const answer = await preparedOf({ workload: 'api-worker' });
    expect(answer).toEqual({
      prepare: 'already_unpinned',
      workload: 'api-worker',
      namespace: 'api',
    });
    expect(answer.plan).toBeUndefined();
    const plan = await api.opList();
    expect(plan.every((row) => row.state !== 'running')).toBe(true);
  });

  test('unmeasured data is not proof of a no-pin: a workload with no recorded fact is the typed unresolvable refusal', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    // `web` records NO pin fact at all: the pin state is UNMEASURED —
    // fail closed, holding nothing, never an already_unpinned claim.
    const answer = await preparedOf({ registration: 'web-prod', workload: 'web' });
    expect(answer).toEqual({
      prepare: 'refused',
      why: { why: 'unresolvable_pin_ownership', workload: 'web' },
    });
    expect(answer.plan).toBeUndefined();
    const plan = await api.opList();
    expect(plan.every((row) => row.state !== 'running')).toBe(true);
  });

  test('typed refusals hold nothing: a missing registration, an unknown workload, a blank child as typed', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const missing = await preparedOf({ registration: 'ghost-app' });
    expect(missing).toEqual({
      prepare: 'refused',
      why: { why: 'missing', selected: 'ghost-app' },
    });
    const unknown = await preparedOf({ workload: 'ghost' });
    expect(unknown).toEqual({
      prepare: 'refused',
      why: {
        why: 'unknown_workload',
        asked: 'ghost',
        available: ['api', 'api-worker', 'api-cron'],
      },
    });
    // A blank child answers as typed — the core's own refusal, never a
    // defaulted sole pick.
    const blank = await preparedOf({ workload: '   ' });
    expect(blank).toEqual({
      prepare: 'refused',
      why: {
        why: 'unknown_workload',
        asked: '   ',
        available: ['api', 'api-worker', 'api-cron'],
      },
    });
    const plan = await api.opList();
    expect(plan.every((row) => row.state !== 'running')).toBe(true);
  });

  test('discard leaves nothing runnable — the bounded confirm cannot write behind it', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    // Dismissed: the confirm cannot run behind a dismiss.
    const dismissed = await readyPlan();
    await api.opDiscard(dismissed.opId);
    await expect(api.opExecute(dismissed.opId, new Channel<OpEvent>())).rejects.toMatchObject({
      error: { code: 'apprafter::desktop::plan_not_found' },
    });
    // The demo pin is exactly where it was: nothing released behind the
    // discard.
    expect((await crFacts()).pin).toEqual({
      pin: 'pinned',
      reference: 'ghcr.io/apprafter-demo/api@sha256:5f8a1c4e7b0d3f6a9c2e5b18d4f7a0c3e6b9d2f5',
    });
    const plan = await api.opList();
    expect(plan.every((row) => row.state !== 'running')).toBe(true);
  });

  test('a target the store does not hold answers an OpId and fails with its own verdict', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const opId = await startUnpin({ target: 'ghost' });
    const row = await untilEnded(opId);
    expect(row.state).toBe('failed');
    const { replay } = await api.opSubscribe(opId, new Channel<OpEvent>());
    const failed = replay.find((event) => event.kind === 'failed');
    if (failed?.kind !== 'failed') throw new Error('no failed event');
    expect(failed.error.code).toBe('apprafter::target::not_found');
  });

  test('a mistyped form is refused as its arguments and starts nothing', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const before = (await api.opList()).length;
    const malformed = [
      // No form object at all.
      {},
      // Every choice is REQUIRED — the workload is never defaulted.
      { args: { target: 'prod-eu', registration: 'api-prod' } },
      { args: { target: 'prod-eu', workload: 'api' } },
      // A null child is a refused argument, not an absent one.
      { args: { target: 'prod-eu', registration: 'api-prod', workload: null } },
      // A workload that is not a string is not the command's shape.
      { args: { target: 'prod-eu', registration: 'api-prod', workload: { name: 'api' } } },
      // No namespace, manager, pin, annotations, identities or modes from
      // the page: every unknown FORM field is refused.
      { args: { target: 'prod-eu', registration: 'api-prod', workload: 'api', namespace: 'api' } },
      { args: { target: 'prod-eu', registration: 'api-prod', workload: 'api', pin: 'repo@x' } },
      {
        args: {
          target: 'prod-eu',
          registration: 'api-prod',
          workload: 'api',
          uid: 'u',
          resourceVersion: '42',
        },
      },
    ] as unknown as Parameters<typeof api.opStartAppUnpinPrepare>[0][];
    for (const form of malformed) {
      await expect(api.opStartAppUnpinPrepare(form)).rejects.toMatchObject({
        error: { code: null },
      });
    }
    expect((await api.opList()).length).toBe(before);
  });

  test('a fresh install re-seeds the demo facts: a released pin is pinned again, whatever ran before', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    // Release the demo pin in THIS install.
    const plan = await readyPlan();
    await api.opExecute(plan.opId, new Channel<OpEvent>());
    const ran = await finishedOf(plan.opId);
    if (ran.status !== 'completed') throw new Error(`the run failed: ${JSON.stringify(ran)}`);
    expect((await crFacts()).pin).toEqual({ pin: 'not_pinned' });
    // A fresh install re-seeds from the immutable table: pinned again,
    // ordering-independent — no test can pollute another's demo.
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    expect((await crFacts()).pin).toEqual({
      pin: 'pinned',
      reference: 'ghcr.io/apprafter-demo/api@sha256:5f8a1c4e7b0d3f6a9c2e5b18d4f7a0c3e6b9d2f5',
    });
    // And the neighbour child never moved: measured-unpinned throughout.
    const worker = await api.appStatus(
      'prod-eu',
      'api-prod',
      'api-worker',
      undefined,
      undefined,
      undefined,
      903,
    );
    const workerReport = foundReport(worker);
    if (workerReport.status.selected.selected !== 'read') {
      throw new Error(
        `expected the workload read: ${JSON.stringify(workerReport.status.selected)}`,
      );
    }
    expect(workerReport.status.selected.detail.cr).toEqual({
      cr: 'found',
      phase: 'Ready',
      pin: { pin: 'not_pinned' },
    });
  });
});

describe('the local scaffold surface (D.6, WI-1089)', () => {
  /** The wizard's choices over the demo checkout. */
  const form = {
    folder: '/picked/landing',
    runtimeSlug: 'bun',
    name: 'demo',
    namespace: 'demo-ns',
    needs: ['pg'],
  };

  /** The typed finished outcome of operation `opId`, narrowed once. */
  const finishedOf = async (opId: number) => {
    const row = await untilEnded(opId);
    expect(row.state).toBe('finished');
    const { replay } = await api.opSubscribe(opId, new Channel<OpEvent>());
    const finished = replay.find((event) => event.kind === 'finished');
    if (finished?.kind !== 'finished')
      throw new Error(`no finished event: ${JSON.stringify(replay)}`);
    return finished.outcome;
  };

  test('the suggestions answer the demo detection beside the closed choices', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const answer = await api.addScaffoldSuggest('/picked/landing', 401);
    expect(answer.detected).toEqual([{ runtime: 'bun', confidence: 'high', marker: 'bun.lock' }]);
    expect(answer.runtimes).toContainEqual({ runtime: 'bun', display: 'Bun' });
    expect(answer.runtimes).toContainEqual({ runtime: 'blank', display: 'blank' });
    expect(answer.needs).toEqual(['pg', 'redis', 'disk']);
    // An empty folder honestly detects nothing but the blank fallback.
    const empty = await api.addScaffoldSuggest('/picked/no-lock', 402);
    expect(empty.detected).toEqual([{ runtime: 'blank', confidence: 'fallback', marker: null }]);
  });

  test('the typed ready answer holds a REAL single-use plan; op_execute runs it once answering done', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const planned = await api.addScaffoldPrepare(form, 403);
    if (planned.scaffold !== 'ready') throw new Error(`expected ready: ${JSON.stringify(planned)}`);
    expect(planned.plan.view.class).toBe('bounded');
    expect(planned.plan.view.target).toBe(null);
    expect(planned.plan.view.title).toBe('Generate the local manifest of demo');
    expect(planned.plan.review.destination).toBe('/picked/landing/apprafter/Application.cue');
    expect(planned.plan.review.gitignore).toEqual({ gitignore: 'absent' });

    const held = planned.plan.view.opId;
    const subscription = await api.opExecute(held, new Channel<OpEvent>());
    expect(Number.isSafeInteger(subscription)).toBe(true);
    const outcome = await finishedOf(held);
    if (outcome.status !== 'completed')
      throw new Error(`the run failed: ${JSON.stringify(outcome)}`);
    expect(outcome.result).toEqual({
      generate: 'done',
      outcome: {
        manifestPath: '/picked/landing/apprafter/Application.cue',
        manifestContent: planned.plan.review.content,
        gitignore: { gitignore: 'absent' },
      },
    });
    // Once: the plan is spent, and the second dispatch is plan_not_found.
    await expect(api.opExecute(held, new Channel<OpEvent>())).rejects.toMatchObject({
      error: { code: 'apprafter::desktop::plan_not_found' },
    });
  });

  test('a reviewed plan discarded like the registration plan refuses its execute', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const planned = await api.addScaffoldPrepare(form, 404);
    if (planned.scaffold !== 'ready') throw new Error(`expected ready: ${JSON.stringify(planned)}`);
    const held = planned.plan.view.opId;
    // The same opDiscard semantic the registration plan's dismiss uses: the
    // plan goes, and no later dispatch can resurrect it.
    await api.opDiscard(held);
    await expect(api.opExecute(held, new Channel<OpEvent>())).rejects.toMatchObject({
      error: { code: 'apprafter::desktop::plan_not_found' },
    });
  });

  test('the gitignore effect and the truthful partial are distinct stories the wizard can show', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    // The reviewed append: the review names it, the run reports it done.
    const append = await api.addScaffoldPrepare(
      { ...form, folder: '/picked/landing-gitignore' },
      405,
    );
    if (append.scaffold !== 'ready') throw new Error(`expected ready: ${JSON.stringify(append)}`);
    expect(append.plan.review.gitignore).toEqual({ gitignore: 'append' });
    expect(append.plan.view.changes[1]).toMatchObject({ kind: 'Gitignore', action: 'update' });
    await api.opExecute(append.plan.view.opId, new Channel<OpEvent>());
    const appendOutcome = await finishedOf(append.plan.view.opId);
    if (appendOutcome.status !== 'completed')
      throw new Error(`the run failed: ${JSON.stringify(appendOutcome)}`);
    expect(appendOutcome.result).toMatchObject({
      generate: 'done',
      outcome: { gitignore: { gitignore: 'appended' } },
    });

    // The truthful partial: the manifest was written but could not be
    // verified — a COMPLETED answer the page reads, the gitignore not
    // attempted. Never a silent success.
    const partial = await api.addScaffoldPrepare(
      { ...form, folder: '/picked/landing-unverified' },
      406,
    );
    if (partial.scaffold !== 'ready') throw new Error(`expected ready: ${JSON.stringify(partial)}`);
    await api.opExecute(partial.plan.view.opId, new Channel<OpEvent>());
    const partialOutcome = await finishedOf(partial.plan.view.opId);
    if (partialOutcome.status !== 'completed')
      throw new Error(`the run failed: ${JSON.stringify(partialOutcome)}`);
    expect(partialOutcome.result).toMatchObject({
      generate: 'written_but_unverified',
      path: '/picked/landing-unverified/apprafter/Application.cue',
      gitignore: { gitignore: 'failed' },
    });
  });

  test('unknown slugs and an existing manifest refuse typed, holding nothing', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const slug = await api.addScaffoldPrepare({ ...form, runtimeSlug: 'makefiles' }, 407);
    expect(slug).toEqual({
      scaffold: 'refused',
      why: {
        why: 'unknown_runtime',
        slug: 'makefiles',
        supported: expect.arrayContaining(['bun', 'blank']),
      },
    });
    const exists = await api.addScaffoldPrepare({ ...form, folder: '/picked/exists' }, 408);
    expect(exists).toEqual({
      scaffold: 'refused',
      why: { why: 'manifest_exists', path: '/picked/exists/apprafter/Application.cue' },
    });
    // Nothing was held behind either refusal.
    await expect(api.opExecute(9999, new Channel<OpEvent>())).rejects.toMatchObject({
      error: { code: 'apprafter::desktop::plan_not_found' },
    });
  });

  test('a shape without its owner readId refuses as its arguments and holds nothing', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    await expect(
      api.addScaffoldSuggest('/picked/landing', undefined as unknown as number),
    ).rejects.toMatchObject({ error: { code: null } });
    await expect(
      api.addScaffoldPrepare({ ...form, needs: 'pg' } as unknown as typeof form, 409),
    ).rejects.toMatchObject({ error: { code: null } });
    // The whole time, nothing was held: a fresh ask still works.
    const planned = await api.addScaffoldPrepare(form, 410);
    expect(planned.scaffold).toBe('ready');
  });
});

describe('the standalone scaffold door (D.6, WI-1134)', () => {
  /** The standalone door's choices over the demo checkout: a fresh CREATE. */
  const create: StandaloneScaffoldArgs = {
    folder: '/picked/landing',
    intent: 'create',
    runtimeSlug: 'bun',
    name: 'demo',
    namespace: 'demo-ns',
    needs: ['pg'],
  };

  /** The typed finished outcome of operation `opId`, narrowed once. */
  const finishedOf = async (opId: number) => {
    const row = await untilEnded(opId);
    expect(row.state).toBe('finished');
    const { replay } = await api.opSubscribe(opId, new Channel<OpEvent>());
    const finished = replay.find((event) => event.kind === 'finished');
    if (finished?.kind !== 'finished')
      throw new Error(`no finished event: ${JSON.stringify(replay)}`);
    return finished.outcome;
  };

  test('a ready CREATE holds a REAL single-use plan; op_execute runs it once answering the typed done', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const planned = await api.scaffoldPrepare(create, 421);
    if (planned.standalone !== 'ready')
      throw new Error(`expected ready: ${JSON.stringify(planned)}`);
    expect(planned.plan.view.class).toBe('bounded');
    expect(planned.plan.view.target).toBe(null);
    expect(planned.plan.view.gesture).toBe('none');
    expect(planned.plan.view.title).toBe('Generate the standalone manifest of demo');
    expect(planned.plan.view.changes[0]).toMatchObject({
      kind: 'LocalManifest',
      object: '/picked/landing/apprafter/Application.cue',
      action: 'create',
    });
    expect(planned.plan.view.changes[1]).toMatchObject({ kind: 'Gitignore' });
    expect(planned.plan.review.destination).toBe('/picked/landing/apprafter/Application.cue');
    expect(planned.plan.review.gitignore).toEqual({ gitignore: 'absent' });
    // A create's review carries neither a replacement nor a legacy module:
    // the optional facts are ABSENT KEYS, never nulls standing in for them —
    // the exact wire omission the core serialises (skip_serializing_if) and
    // the generated type's `replaces?` / `legacyModule?` promise.
    expect('replaces' in planned.plan.review).toBe(false);
    expect('legacyModule' in planned.plan.review).toBe(false);
    expect(planned.plan.review).not.toHaveProperty('replaces');
    expect(planned.plan.review).not.toHaveProperty('legacyModule');

    const held = planned.plan.view.opId;
    await api.opExecute(held, new Channel<OpEvent>());
    const outcome = await finishedOf(held);
    if (outcome.status !== 'completed')
      throw new Error(`the run failed: ${JSON.stringify(outcome)}`);
    expect(outcome.result).toMatchObject({
      generate: 'done',
      outcome: {
        manifest: {
          manifest: 'created',
          path: '/picked/landing/apprafter/Application.cue',
          content: planned.plan.review.content,
        },
        cleanup: { cleanup: 'absent' },
        gitignore: { gitignore: 'absent' },
      },
    });
    // Once: the spent id is plan_not_found, exactly the native lifecycle.
    await expect(api.opExecute(held, new Channel<OpEvent>())).rejects.toMatchObject({
      error: { code: 'apprafter::desktop::plan_not_found' },
    });
  });

  test('the closed intent decides: an existing manifest refuses a CREATE and nothing standing refuses a REPLACE', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const exists = await api.scaffoldPrepare({ ...create, folder: '/picked/exists' }, 422);
    expect(exists).toEqual({
      standalone: 'refused',
      why: { why: 'manifest_exists', path: '/picked/exists/apprafter/Application.cue' },
    });
    const nothing = await api.scaffoldPrepare(
      { ...create, folder: '/picked/nothing-there', intent: 'replace' },
      423,
    );
    expect(nothing).toEqual({
      standalone: 'refused',
      why: {
        why: 'nothing_to_replace',
        path: '/picked/nothing-there/apprafter/Application.cue',
      },
    });
    // Neither refusal held anything runnable.
    await expect(api.opExecute(9999, new Channel<OpEvent>())).rejects.toMatchObject({
      error: { code: 'apprafter::desktop::plan_not_found' },
    });
  });

  test('a ready REPLACE reviews the standing file and lands the replaced receipt', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const planned = await api.scaffoldPrepare(
      { ...create, folder: '/picked/exists', intent: 'replace' },
      424,
    );
    if (planned.standalone !== 'ready')
      throw new Error(`expected ready: ${JSON.stringify(planned)}`);
    const manifestRow = planned.plan.view.changes[0];
    if (manifestRow === undefined) throw new Error('no manifest row');
    expect(manifestRow).toMatchObject({
      kind: 'LocalManifest',
      action: 'replace',
    });
    expect(manifestRow.detail).toContain(`replaces a ${'old bytes\n'.length}-byte manifest`);
    // A replace's review PRESENTS the replacement as a real key — the one
    // intent whose review carries it — and still carries no legacy module.
    expect('replaces' in planned.plan.review).toBe(true);
    expect(planned.plan.review.replaces).toEqual({
      path: '/picked/exists/apprafter/Application.cue',
      sizeBytes: 'old bytes\n'.length,
    });
    expect('legacyModule' in planned.plan.review).toBe(false);
    await api.opExecute(planned.plan.view.opId, new Channel<OpEvent>());
    const outcome = await finishedOf(planned.plan.view.opId);
    if (outcome.status !== 'completed')
      throw new Error(`the run failed: ${JSON.stringify(outcome)}`);
    expect(outcome.result).toMatchObject({
      generate: 'done',
      outcome: {
        manifest: { manifest: 'replaced', path: '/picked/exists/apprafter/Application.cue' },
        cleanup: { cleanup: 'absent' },
      },
    });
  });

  test('a reviewed legacy module rides the review, the plan row and the removed receipt', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const planned = await api.scaffoldPrepare({ ...create, folder: '/picked/legacy' }, 425);
    if (planned.standalone !== 'ready')
      throw new Error(`expected ready: ${JSON.stringify(planned)}`);
    // The create intent over a legacy folder: the legacy module PRESENTS,
    // the replacement does not — each optional fact rides only its own arm.
    expect('legacyModule' in planned.plan.review).toBe(true);
    expect(planned.plan.review.legacyModule).toEqual({
      paths: ['apprafter/cue.mod', 'apprafter/cue.mod/pkg.cue'],
    });
    expect('replaces' in planned.plan.review).toBe(false);
    expect(planned.plan.view.changes[1]).toMatchObject({
      kind: 'LegacyModule',
      object: '/picked/legacy/apprafter/cue.mod',
      action: 'delete',
    });
    await api.opExecute(planned.plan.view.opId, new Channel<OpEvent>());
    const outcome = await finishedOf(planned.plan.view.opId);
    if (outcome.status !== 'completed')
      throw new Error(`the run failed: ${JSON.stringify(outcome)}`);
    expect(outcome.result).toMatchObject({
      generate: 'done',
      outcome: {
        cleanup: {
          cleanup: 'removed',
          removed: ['apprafter/cue.mod/pkg.cue', 'apprafter/cue.mod'],
        },
      },
    });
  });

  test('the truthful partial and every typed refusal hold nothing writable', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const partial = await api.scaffoldPrepare(
      { ...create, folder: '/picked/landing-unverified' },
      426,
    );
    if (partial.standalone !== 'ready')
      throw new Error(`expected ready: ${JSON.stringify(partial)}`);
    await api.opExecute(partial.plan.view.opId, new Channel<OpEvent>());
    const outcome = await finishedOf(partial.plan.view.opId);
    if (outcome.status !== 'completed')
      throw new Error(`the run failed: ${JSON.stringify(outcome)}`);
    expect(outcome.result).toMatchObject({
      generate: 'written_but_unverified',
      path: '/picked/landing-unverified/apprafter/Application.cue',
      cleanup: { cleanup: 'not_attempted' },
      gitignore: { gitignore: 'failed' },
    });

    const slug = await api.scaffoldPrepare({ ...create, runtimeSlug: 'makefiles' }, 427);
    expect(slug).toEqual({
      standalone: 'refused',
      why: {
        why: 'unknown_runtime',
        slug: 'makefiles',
        supported: expect.arrayContaining(['bun', 'blank']),
      },
    });
  });

  test('a malformed shape refuses as its arguments and holds nothing', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    await expect(
      api.scaffoldPrepare({ ...create, intent: 'force' } as unknown as typeof create, 428),
    ).rejects.toMatchObject({ error: { code: null } });
    await expect(api.scaffoldPrepare(create, undefined as unknown as number)).rejects.toMatchObject(
      { error: { code: null } },
    );
    // Nothing was held behind either refusal: a fresh ask still works.
    const planned = await api.scaffoldPrepare(create, 429);
    expect(planned.standalone).toBe('ready');
  });
});

describe('the harness fixture routing (WI-816)', () => {
  test('a case override routes the node operation for an existing target', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    mockD5State().cases.set('lab', { ...PROD_EU_CASES, node: 'node-no-address' });
    const opId = await api.opStartNodeStatus('lab');
    const row = await untilEnded(opId);
    expect(row.state).toBe('finished');
    const { replay } = await api.opSubscribe(opId, new Channel<OpEvent>());
    const finished = replay.find((event) => event.kind === 'finished');
    if (finished?.kind !== 'finished') throw new Error('no finished event');
    expect(finished.outcome).toEqual(nodeOutcome('node-no-address'));
  });

  test('an override never bypasses a target the store does not hold', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    mockD5State().cases.set('ghost', { ...PROD_EU_CASES });
    const envelope = await api.clusterStatus('ghost', 91);
    expect(envelope.report).toBeNull();
    expect(envelope.reach).toMatchObject({
      status: 'failed',
      error: { code: 'apprafter::target::not_found', fields: { name: 'ghost' } },
    });
    const opId = await api.opStartNodeStatus('ghost');
    const row = await untilEnded(opId);
    expect(row.state).toBe('failed');
  });
});

describe('the page reads’ cancellation by the shell', () => {
  test('a lock trips every pending read, as Rust’s hook cancels the page’s reads', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const pending = api.clusterStatus('prod-eu', 21);
    const staging = api.clusterTop('staging', 22);
    await api.lockNow();
    const cancelledCode = 'apprafter::op::cancelled';
    await expect(pending).rejects.toMatchObject({ error: { code: cancelledCode } });
    await expect(staging).rejects.toMatchObject({ error: { code: cancelledCode } });
    expect(mockD5State().pendingReads.size).toBe(0);
  });

  test('an old read’s settle timer never touches a new registration made after a reinstall', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const old = refused(() => api.clusterStatus('prod-eu', 5));
    const oldState = mockD5State();
    installMockIpc({ opDelayMs: 0 });
    expect((await old).error.code).toBe('apprafter::op::cancelled');
    expect(oldState.pendingReads.size).toBe(0);
    await api.unlock();
    // The NEW state owns id 5 now; the old timer must leave it alone.
    const fresh = api.clusterStatus('prod-eu', 5);
    await settleIpc();
    await expect(fresh).resolves.toEqual(statusFixture('status-healthy'));
    expect(mockD5State().pendingReads.size).toBe(0);
  });

  test('quit cancels pending reads and an unknown target cannot reuse an owned id', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const pending = refused(() => api.clusterStatus('prod-eu', 51));
    const duplicate = await refused(() => api.clusterStatus('ghost', 51));
    expect(duplicate.error.code).toBe('apprafter::desktop::internal');
    await api.quit();
    expect((await pending).error.code).toBe('apprafter::op::cancelled');
    expect(mockD5State().pendingReads.size).toBe(0);
  });
});

describe('the notifier and the inbox', () => {
  test('pulses are honest about never having been read, and a toggle persists', async () => {
    installMockIpc();
    await api.unlock();
    const info = await api.notifierInfo();
    expect(info.state).toEqual({ status: 'running' });
    const prod = info.targets.find((pulse) => pulse.target === 'prod-eu');
    expect(prod).toMatchObject({
      health: 'unknown',
      reach: null,
      checkedAt: null,
      lastContact: null,
      nextCheck: null,
      enabled: true,
    });
    // The unreadable target is never enabled.
    const broken = info.targets.find((pulse) => pulse.target === 'broken');
    expect(broken?.enabled).toBe(false);
    // A real preference persists for the session, the rest untouched.
    await api.notifierSetTarget('prod-eu', false);
    const after = await api.notifierInfo();
    expect(after.targets.find((pulse) => pulse.target === 'prod-eu')?.enabled).toBe(false);
    expect(after.targets.find((pulse) => pulse.target === 'staging')?.enabled).toBe(true);
  });

  test('marks really persist: one entry, then all, with unknown ids a no-op', async () => {
    installMockIpc();
    await api.unlock();
    const before = await api.inboxList();
    expect(before.map((entry) => entry.id)).toEqual(['d5-inbox-1', 'd5-inbox-2']);
    expect(before[0]?.read).toBe(false);
    expect(before[1]?.read).toBe(true);
    await api.inboxMark(['d5-inbox-1'], true);
    expect((await api.inboxList()).map((entry) => entry.read)).toEqual([true, true]);
    // Unknown ids change nothing, and are no error.
    await api.inboxMark(['absent'], false);
    expect((await api.inboxList()).map((entry) => entry.read)).toEqual([true, true]);
    // A fresh clone every read: mutating an answer leaves the session's state alone.
    const answer = await api.inboxList();
    const firstEntry = answer[0];
    if (firstEntry === undefined) throw new Error('the demo entry is there');
    firstEntry.read = false;
    expect((await api.inboxList())[0]?.read).toBe(true);
    await api.inboxMark(['d5-inbox-1', 'd5-inbox-2'], false);
    expect((await api.inboxList()).every((entry) => !entry.read)).toBe(true);
    await api.inboxMarkAllRead();
    expect((await api.inboxList()).every((entry) => entry.read)).toBe(true);
  });
});
