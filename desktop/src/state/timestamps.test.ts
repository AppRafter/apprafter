// SPDX-License-Identifier: FSL-1.1-Apache-2.0
import { describe, expect, test } from 'bun:test';
import { formatLocalTimestamp } from './timestamps';

describe('formatLocalTimestamp', () => {
  test('returns null for null, undefined, or blank strings', () => {
    expect(formatLocalTimestamp(null)).toBe(null);
    expect(formatLocalTimestamp(undefined)).toBe(null);
    expect(formatLocalTimestamp('')).toBe(null);
    expect(formatLocalTimestamp('   \t\n  ')).toBe(null);
  });

  test('formats ISO timestamps in the given timezone with a UTC tooltip', () => {
    const raw = '2026-10-01T12:00:00Z';
    const moscow = formatLocalTimestamp(raw, { locale: 'en-US', timeZone: 'Europe/Moscow' });
    expect(moscow).not.toBeNull();
    expect(moscow?.display).toContain('Oct 1, 2026');
    expect(moscow?.display).toContain('15:00');
    expect(moscow?.title).toContain('15:00:00');
    expect(moscow?.title).toContain('(UTC: 2026-10-01T12:00:00Z)');
    expect(moscow?.epochMs).toBe(Date.parse(raw));

    const ny = formatLocalTimestamp(raw, { locale: 'en-US', timeZone: 'America/New_York' });
    expect(ny).not.toBeNull();
    expect(ny?.display).toContain('Oct 1, 2026');
    expect(ny?.display).toContain('08:00');
    expect(ny?.title).toContain('08:00:00');
    expect(ny?.title).toContain('(UTC: 2026-10-01T12:00:00Z)');
    expect(ny?.epochMs).toBe(Date.parse(raw));
  });

  test('falls back safely when timestamp is unparseable', () => {
    const fallback = formatLocalTimestamp('not-a-timestamp');
    expect(fallback).toEqual({
      display: 'not-a-timestamp',
      title: 'not-a-timestamp',
      epochMs: null,
    });
  });
});
