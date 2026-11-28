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
import { settleIpc } from '../../test/settle';
import * as api from '../api';
import { IpcError } from '../api';
import { D5_FIXTURES } from '../generated/fixtures/d5-reports';
import type { OpEvent } from '../generated/OpEvent';
import { PROD_EU_CASES } from './d5';
import { nodeOutcome, platformFixture, statusFixture, topFixture } from './d5-fixtures';
import { installMockIpc, mockD5State } from './index';

afterEach(async () => {
  await settleIpc();
  clearMocks();
});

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
    const rows = await api.appList('prod-eu', 21);
    expect(rows.reach).toEqual({ status: 'reached' });
    expect(rows.report).toHaveLength(3);
    // An agreeing bundle: the fold says so, word for word the cluster's own.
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
    expect(await api.appList('staging', 22)).toMatchObject({ report: [] });
    // A second read is the table cloned, not the mock's own rows: mutating an
    // answer cannot corrupt the next one.
    const again = await api.appList('prod-eu', 23);
    expect(again.report).toHaveLength(3);
    expect(again.report).not.toBe(rows.report);
  });

  test('an unknown target answers the store refusal as a FAILED read, never a rejection', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const envelope = await api.appList('ghost', 24);
    expect(envelope.report).toBeNull();
    expect(envelope.reach).toMatchObject({
      status: 'failed',
      error: { code: 'apprafter::target::not_found', fields: { name: 'ghost' } },
    });
  });

  test('read_cancel trips the page read while it is in flight, with Rust’s cancelled error', async () => {
    installMockIpc({ opDelayMs: 0, holdReads: ['apps'] });
    await api.unlock();
    const pending = api.appList('prod-eu', 25);
    await api.readCancel(25);
    const error = await refused(() => pending);
    expect(error.error.code).toBe('apprafter::op::cancelled');
    expect(mockD5State().pendingReads.has(25)).toBe(false);
  });

  test('a duplicate active id is refused without replacing the original', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    // Same tick: the first read still owns id 26 when the second asks for it.
    const first = api.appList('prod-eu', 26);
    const second = refused(() => api.appList('staging', 26));
    expect(await first).toMatchObject({ reach: { status: 'reached' }, report: expect.any(Array) });
    const error = await second;
    expect(error.error.code).toBe('apprafter::desktop::internal');
    expect(error.error.message).toContain('read 26 is already running');
    // The ended read freed its id: a fresh one owns it now.
    expect(await api.appList('staging', 26)).toMatchObject({ report: [] });
  });

  test('the shell’s lock cancels the page’s reads, the app list included', async () => {
    installMockIpc({ opDelayMs: 0, holdReads: ['apps'] });
    await api.unlock();
    const pending = api.appList('prod-eu', 27);
    await api.lockNow();
    const error = await refused(() => pending);
    expect(error.error.code).toBe('apprafter::op::cancelled');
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
