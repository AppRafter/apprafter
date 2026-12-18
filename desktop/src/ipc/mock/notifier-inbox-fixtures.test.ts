// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The paired fixture data, checked against itself (WI-784): the TypeScript
// literal and the JSON file carry the same rows, and the pack's declared
// invariants — all thirteen kinds, both targets, the Rust-computed unread
// count, gap rows read, and the deterministic newest-first stamps inside a
// thirty-day window — hold in the data alone. No rows are rebuilt here, no
// clock is sampled, and no wording is re-derived: the Rust byte-exact tests
// own the genuine values; these checks prove the paired artifacts agree and
// the declared shape holds.
import { expect, test } from 'bun:test';
import type { InboxItem } from '../generated/InboxItem';
import { NOTIFIER_INBOX_FIXTURES } from './notifier-inbox-fixtures';
import packJson from './notifier-inbox-fixtures.json';

// The frozen thirteen kinds on the wire, the test's own declared oracle.
const ALL_THIRTEEN = [
  'approval',
  'degraded',
  'recovered',
  'platform',
  'pressure',
  'update',
  'backup',
  'backup_failed',
  'integrity_failed',
  'warn',
  'offline',
  'back_online',
  'gap',
] as const;

const THIRTY_DAYS_MS = 30 * 24 * 60 * 60 * 1000;

test('the TypeScript literal and the paired JSON carry the same rows', () => {
  // The widened view of the literal: mutable `InboxItem[]` so the paired
  // JSON import (whose primitives tsc widens) compares against it both ways.
  const pack: { now: number; unreadCount: number; items: InboxItem[] } = {
    ...NOTIFIER_INBOX_FIXTURES,
    items: [...NOTIFIER_INBOX_FIXTURES.items],
  };
  expect(packJson).toEqual(pack);
});

test('the pack is the declared nineteen-row shape over now, unreadCount and items', () => {
  expect(NOTIFIER_INBOX_FIXTURES.now).toBe(1793707200000);
  expect(NOTIFIER_INBOX_FIXTURES.items).toHaveLength(19);
  const unread = NOTIFIER_INBOX_FIXTURES.items.filter((item) => !item.read);
  const unreadCount: number = NOTIFIER_INBOX_FIXTURES.unreadCount;
  expect(unreadCount).toBe(unread.length);
});

test('all thirteen kinds appear and exactly the two declared targets are present', () => {
  const items = NOTIFIER_INBOX_FIXTURES.items;
  const kinds = new Set(items.map((item) => item.kind));
  expect(kinds).toEqual(new Set(ALL_THIRTEEN));
  const targets = new Set(items.map((item) => item.target));
  expect([...targets].sort()).toEqual(['fixture-prod', 'fixture-stage']);
  const prod = items.filter((item) => item.target === 'fixture-prod');
  const stage = items.filter((item) => item.target === 'fixture-stage');
  expect(prod).toHaveLength(17);
  expect(stage).toHaveLength(2);
});

test('the ids are the declared display order and the stamps are newest-first within thirty days', () => {
  const items = NOTIFIER_INBOX_FIXTURES.items;
  items.forEach((item, index) => {
    const id: string = item.id;
    expect(id).toBe(`fixture-inbox-${String(index + 1).padStart(3, '0')}`);
  });
  let previous = Number.POSITIVE_INFINITY;
  for (const item of items) {
    expect(item.at).toBeLessThan(previous);
    previous = item.at;
    expect(item.at).toBeLessThanOrEqual(NOTIFIER_INBOX_FIXTURES.now);
    expect(item.at).toBeGreaterThanOrEqual(NOTIFIER_INBOX_FIXTURES.now - THIRTY_DAYS_MS);
  }
});

test('gap rows stay read and the four found-after rows carry their historical spans', () => {
  const items = NOTIFIER_INBOX_FIXTURES.items;
  for (const item of items) {
    if (item.kind === 'gap') {
      expect(item.read).toBe(true);
      expect(item.afterGap).toBeNull();
    }
  }
  const foundAfter = items.filter((item) => item.afterGap !== null);
  expect(foundAfter).toHaveLength(4);
  const reasons = foundAfter.map((item) => item.afterGap?.reason).sort();
  expect(reasons).toEqual(['locked', 'not_running', 'store_refused', 'target_off']);
  for (const item of foundAfter) {
    expect(item.read).toBe(true);
    expect(item.afterGap?.to).toBe(item.at);
    expect(item.body).toContain('found after ');
  }
});
