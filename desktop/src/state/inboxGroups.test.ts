// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Inbox page's calendar grouping (WI-786), against explicit clocks and zones only: every
// epoch here is a number or a parse of a written-down UTC instant — never a hidden Date.now.
// The day labels are display chrome for a list, so the assertions pin the DST corners, the day
// boundaries and the honest unavailable words — never a business horizon. The accepted fixture
// pack is only a convenient set of real appended instants; grouping must not judge them.
import { describe, expect, test } from 'bun:test';
import type { InboxItem } from '../ipc/generated/InboxItem';
import { NOTIFIER_INBOX_FIXTURES } from '../ipc/mock/notifier-inbox-fixtures';
import { formatInboxTime, groupInboxByDay } from './inboxGroups';

const pack = NOTIFIER_INBOX_FIXTURES;
const iso = (instant: string): number => Date.parse(instant);

// A real accepted fixture row with only the caller id and the presentation instant changed:
// the date edges below carry genuine producer fields and words, never an invented record.
const template = pack.items.find((item) => item.id === 'fixture-inbox-012');
if (template === undefined) throw new Error('the accepted pack lost fixture-inbox-012');
const carrier = (id: string, at: number): InboxItem => ({ ...template, id, at });

// A u64 max as a JS number: written out the literal would lose precision (biome
// noPrecisionLoss), so it is computed — at runtime it is 2^64, still finite, still far past
// the representable bounds the formatter answers.
const u64max = 2 ** 64 - 1;

const deepFreeze = <T>(value: T): T => {
  if (Array.isArray(value)) {
    for (const member of value) deepFreeze(member);
  } else if (value !== null && typeof value === 'object') {
    for (const member of Object.values(value as Record<string, unknown>)) deepFreeze(member);
  }
  Object.freeze(value);
  return value;
};

describe('groupInboxByDay', () => {
  test('the accepted fixture pack groups to Today, Yesterday and two older dates in UTC', () => {
    const groups = groupInboxByDay(pack.items, pack.now, 'UTC');
    expect(groups.map((day) => day.label)).toEqual([
      'Today',
      'Yesterday',
      '20 Oct 2026',
      '16 Oct 2026',
    ]);
    expect(groups.map((day) => day.items.length)).toEqual([6, 4, 3, 6]);
    // The append order Rust produced is the order every group keeps.
    expect(groups.flatMap((day) => day.items.map((item) => item.id))).toEqual(
      pack.items.map((item) => item.id),
    );
  });

  test('spring forward: yesterday is the calendar day, not 24 hours back — the skipped morning reads right', () => {
    // New York, 2026: 8 Mar is the 23-hour day (02:00 EST -> 03:00 EDT). At 00:30 EDT on the
    // 9th, `now` minus 24 hours lands on 7 Mar 23:30 EST — naive grouping would call 8 Mar a
    // plain date. Calendar grouping must not.
    const now = iso('2026-03-09T04:30:00Z'); // 00:30 EDT, Mon 9 Mar
    const during = carrier('during', iso('2026-03-08T16:00:00Z')); // noon EDT on the 23-hour day
    const before = carrier('before', iso('2026-03-07T17:00:00Z')); // noon EST, Sat 7 Mar
    const groups = groupInboxByDay([during, before], now, 'America/New_York');
    expect(groups.map((day) => day.label)).toEqual(['Yesterday', '7 Mar 2026']);
  });

  test('fall back: both edges of the 25-hour day are Yesterday, the morning after is Today', () => {
    // New York, 2026: 1 Nov is the 25-hour day (02:00 EDT -> 01:00 EST).
    const now = iso('2026-11-02T05:30:00Z'); // 00:30 EST, Mon 2 Nov
    const late = carrier('late', iso('2026-11-02T04:30:00Z')); // 23:30 EST, Sun 1 Nov
    const early = carrier('early', iso('2026-11-01T04:30:00Z')); // 00:30 EDT, the same Sunday
    const saturday = carrier('saturday', iso('2026-10-31T16:00:00Z')); // noon EDT, Sat 31 Oct
    const monday = carrier('monday', iso('2026-11-02T05:00:00Z')); // 00:00 EST, Mon 2 Nov
    const groups = groupInboxByDay([late, early, saturday, monday], now, 'America/New_York');
    expect(groups.map((day) => [day.label, day.items.length])).toEqual([
      ['Yesterday', 2],
      ['31 Oct 2026', 1],
      ['Today', 1],
    ]);
  });

  test('a zone east of UTC draws its own boundary: 23:59 is Yesterday, midnight is Today', () => {
    const now = iso('2026-01-01T22:30:00Z'); // 00:30 on 2 Jan, Europe/Tallinn (UTC+2)
    const eve = carrier('eve', iso('2026-01-01T21:59:00Z')); // 23:59 on 1 Jan local
    const dawn = carrier('dawn', iso('2026-01-01T22:00:00Z')); // 00:00 on 2 Jan local
    const groups = groupInboxByDay([eve, dawn], now, 'Europe/Tallinn');
    expect(groups.map((day) => day.label)).toEqual(['Yesterday', 'Today']);
  });

  test('a finite instant outside the representable range is unavailable, and nothing throws', () => {
    // ECMA-402 answers a RangeError past ±8.64e15 ms: finite is not representable. A u64 max
    // and Number.MAX_VALUE are both finite, and both must answer honest words, never a throw.
    const groups = groupInboxByDay(
      [carrier('u64max', u64max), carrier('deep-past', -u64max)],
      pack.now,
      'UTC',
    );
    expect(groups.map((day) => day.label)).toEqual(['Date unavailable']);
    expect(groups.flatMap((day) => day.items.map((item) => item.id))).toEqual([
      'u64max',
      'deep-past',
    ]);
    expect(formatInboxTime(u64max, 'UTC')).toBe('Time unavailable');
    expect(formatInboxTime(Number.MAX_VALUE, 'UTC')).toBe('Time unavailable');
    // The bound itself is representable, inclusive.
    expect(formatInboxTime(8.64e15, 'UTC')).toBe('00:00');
  });

  test('a clock the caller cannot represent: valid rows keep their own date labels, nothing throws', () => {
    expect(() => groupInboxByDay(pack.items, Number.MAX_VALUE, 'UTC')).not.toThrow();
    expect(() => groupInboxByDay(pack.items, u64max, 'UTC')).not.toThrow();
    const outOfRange = groupInboxByDay(pack.items, Number.MAX_VALUE, 'UTC');
    expect(outOfRange.map((day) => day.label)).toEqual([
      '3 Nov 2026',
      '2 Nov 2026',
      '20 Oct 2026',
      '16 Oct 2026',
    ]);
  });

  test('yesterday is right on the fall-back day itself, whose morning ran at the earlier offset', () => {
    // New York, 1 Nov 2026: the day began at EDT (-4) and became EST (-5) mid-afternoon. At
    // noon EST ON that 25-hour day, the calendar day before it is 31 Oct — a duration-based
    // prior day answers the wrong date for the rest of a day that changed its offset.
    const now = iso('2026-11-01T17:00:00Z'); // 12:00 EST, on the 25-hour day
    const saturday = carrier('saturday', iso('2026-10-31T16:00:00Z')); // 12:00 EDT, 31 Oct
    const dawn = carrier('dawn', iso('2026-11-01T04:30:00Z')); // 00:30 EDT, this same day
    const noon = carrier('noon', iso('2026-11-01T17:30:00Z')); // 12:30 EST, this same day
    const groups = groupInboxByDay([saturday, dawn, noon], now, 'America/New_York');
    expect(groups.map((day) => [day.label, day.items.length])).toEqual([
      ['Yesterday', 1],
      ['Today', 2],
    ]);
  });

  test('yesterday is right on the spring-forward day itself, whose morning ran at the later offset', () => {
    const now = iso('2026-03-08T16:00:00Z'); // 12:00 EDT, New York, on the 23-hour day
    const saturday = carrier('saturday', iso('2026-03-07T17:00:00Z')); // 12:00 EST, 7 Mar
    const noon = carrier('noon', iso('2026-03-08T16:30:00Z')); // 12:30 EDT, this same day
    const groups = groupInboxByDay([saturday, noon], now, 'America/New_York');
    expect(groups.map((day) => day.label)).toEqual(['Yesterday', 'Today']);
  });

  test('interleaved days keep their input order: runs of one day stay put, none is re-sorted', () => {
    const now = iso('2026-11-03T12:00:00Z');
    const t1 = carrier('t1', iso('2026-11-03T10:00:00Z'));
    const y1 = carrier('y1', iso('2026-11-02T10:00:00Z'));
    const t2 = carrier('t2', iso('2026-11-03T09:00:00Z'));
    // Merging the two Today rows would drag t2 above y1 and rewrite the append order: runs stay.
    const groups = groupInboxByDay([t1, y1, t2], now, 'UTC');
    expect(groups.map((day) => [day.label, day.items.map((item) => item.id)])).toEqual([
      ['Today', ['t1']],
      ['Yesterday', ['y1']],
      ['Today', ['t2']],
    ]);
    // Repeated labels stay distinct list keys.
    expect(groups[0]?.key).not.toBe(groups[2]?.key);
  });

  test('epoch zero is its own honest date, never clamped to Today', () => {
    const groups = groupInboxByDay([carrier('zero', 0)], pack.now, 'UTC');
    expect(groups.map((day) => day.label)).toEqual(['1 Jan 1970']);
  });

  test('an unrepresentable instant is unavailable, never clamped to 1970 or today', () => {
    const groups = groupInboxByDay(
      [carrier('nan', Number.NaN), carrier('infinite', Number.POSITIVE_INFINITY)],
      pack.now,
      'UTC',
    );
    expect(groups.map((day) => day.label)).toEqual(['Date unavailable']);
    expect(groups.flatMap((day) => day.items.map((item) => item.id))).toEqual(['nan', 'infinite']);
    expect(formatInboxTime(Number.NaN, 'UTC')).toBe('Time unavailable');
    expect(formatInboxTime(Number.POSITIVE_INFINITY, 'UTC')).toBe('Time unavailable');
  });

  test('a clock the caller cannot state: days label by their own dates, never Today', () => {
    const groups = groupInboxByDay(pack.items, Number.NaN, 'UTC');
    expect(groups.map((day) => day.label)).toEqual([
      '3 Nov 2026',
      '2 Nov 2026',
      '20 Oct 2026',
      '16 Oct 2026',
    ]);
  });

  test('an unknown zone is unavailable, never silently re-read as UTC', () => {
    const groups = groupInboxByDay(pack.items, pack.now, 'Not/AZone');
    expect(groups.map((day) => day.label)).toEqual(['Date unavailable']);
    expect(groups.flatMap((day) => day.items.map((item) => item.id)).length).toBe(19);
    expect(formatInboxTime(0, 'Not/AZone')).toBe('Time unavailable');
  });

  test('formatInboxTime: a 24-hour wall clock in the zone that was asked', () => {
    expect(formatInboxTime(iso('2026-11-03T11:45:00Z'), 'UTC')).toBe('11:45');
    expect(formatInboxTime(iso('2026-11-03T11:45:00Z'), 'America/New_York')).toBe('06:45'); // EST
    expect(formatInboxTime(iso('2026-07-03T11:45:00Z'), 'America/New_York')).toBe('07:45'); // EDT
  });

  test('both sides of a fall-back read the same wall clock — that is what the zone said', () => {
    expect(formatInboxTime(iso('2026-11-01T05:30:00Z'), 'America/New_York')).toBe('01:30'); // EDT
    expect(formatInboxTime(iso('2026-11-01T06:30:00Z'), 'America/New_York')).toBe('01:30'); // EST
  });

  test('grouping never rewrites or rebuilds an entry: even a frozen pack groups unharmed', () => {
    const frozen = deepFreeze(structuredClone(pack.items));
    const group = () => groupInboxByDay(frozen, pack.now, 'UTC');
    expect(group).not.toThrow();
    const flat = group().flatMap((day) => day.items);
    expect(flat.length).toBe(19);
    expect(flat.every((item, index) => item === frozen[index])).toBe(true);
    // And what came back is exactly what went in, byte for byte.
    expect(group().flatMap((day) => day.items.map((item) => item.title))).toEqual(
      pack.items.map((item) => item.title),
    );
  });
});
