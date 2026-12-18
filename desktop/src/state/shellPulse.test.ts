// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The acceptance verdict is pure: every test hands it a literal query-state slice and ask,
// and reads the view (or the null) that comes back. No clock, no cache, no subscription —
// the session instant and the cadence are arguments, so staleness and retained-error
// rejections are exact facts, not waits.
import { describe, expect, test } from 'bun:test';
import type { LiveRead } from '../ipc/generated/LiveRead';
import type { StatusReport } from '../ipc/generated/StatusReport';
import { acceptShownOverviewStatus, type ShownStatusQueryState } from './shellPulse';

/** The generated fixture's reached zero read, with every fact the test overrides. */
const reachedZero = (): LiveRead<StatusReport> => ({
  at: 1_700_000_000_000,
  reach: { status: 'reached' },
  report: {
    target: { name: 'prod-eu', clusterName: 'prod', tier: null, provider: null },
    reach: { status: 'reached' },
    platform: { status: 'not_checked' },
    backups: null,
    apps: { status: 'not_checked' },
    plans: { status: 'read', value: { plans: [] } },
    summary: {
      approvals: 0,
      health: 'ok',
      nodeDiskPressure: false,
      platformVersion: null,
      problemApps: 0,
      upgradeAvailable: null,
    },
  },
});

const state = (over: Partial<ShownStatusQueryState> = {}): ShownStatusQueryState => ({
  status: 'success',
  data: reachedZero(),
  dataUpdatedAt: 60_000,
  ...over,
});

const ask = (over: { target?: string; now?: number; cadenceMs?: number } = {}) => ({
  target: 'prod-eu',
  now: 64_000,
  cadenceMs: 5_000,
  ...over,
});

describe('acceptShownOverviewStatus (WI-971, correction 429ce3e5)', () => {
  test('a fresh reached zero is accepted and carried as a known number', () => {
    expect(acceptShownOverviewStatus(state(), ask())).toEqual({ approvals: 0, health: 'ok' });
  });

  test('a retained error never speaks, whatever success data the entry still holds', () => {
    expect(acceptShownOverviewStatus(state({ status: 'error' }), ask())).toBeNull();
  });

  test('a pending entry and a missing entry answer nothing', () => {
    expect(acceptShownOverviewStatus(state({ status: 'pending' }), ask())).toBeNull();
    expect(acceptShownOverviewStatus(null, ask())).toBeNull();
    expect(acceptShownOverviewStatus(state({ data: undefined }), ask())).toBeNull();
  });

  test('a non-reached read and a report-less read answer nothing', () => {
    const failed = state({
      data: {
        at: 1_700_000_000_000,
        reach: { status: 'unreachable', error: null },
      } as unknown as LiveRead<StatusReport>,
    });
    expect(acceptShownOverviewStatus(failed, ask())).toBeNull();
    const reportless = reachedZero();
    (reportless as { report: StatusReport | null }).report = null;
    expect(acceptShownOverviewStatus(state({ data: reportless }), ask())).toBeNull();
  });

  test('a read whose receipt is not a real instant answers nothing', () => {
    const bogus = reachedZero();
    (bogus as { at: number }).at = Number.NaN;
    expect(acceptShownOverviewStatus(state({ data: bogus }), ask())).toBeNull();
  });

  test('a retained entry for another target never speaks for this one', () => {
    const moved = reachedZero();
    if (moved.report !== null) moved.report.target.name = 'staging';
    expect(acceptShownOverviewStatus(state({ data: moved }), ask())).toBeNull();
  });

  test('an unknown count is never promoted; a non-finite count is no count', () => {
    const unread = reachedZero();
    if (unread.report !== null) unread.report.summary.approvals = null;
    expect(acceptShownOverviewStatus(state({ data: unread }), ask())).toBeNull();
    const weird = reachedZero();
    if (weird.report !== null)
      (weird.report.summary as { approvals: number | null }).approvals = Number.NaN;
    expect(acceptShownOverviewStatus(state({ data: weird }), ask())).toBeNull();
  });

  test('an age at or past the cadence answers nothing; just inside stands', () => {
    expect(acceptShownOverviewStatus(state(), ask({ now: 65_000 }))).toBeNull();
    expect(acceptShownOverviewStatus(state(), ask({ now: 64_999 }))).toEqual({
      approvals: 0,
      health: 'ok',
    });
  });

  test('a receipt that is not a real instant answers nothing', () => {
    expect(acceptShownOverviewStatus(state({ dataUpdatedAt: Number.NaN }), ask())).toBeNull();
  });
});
