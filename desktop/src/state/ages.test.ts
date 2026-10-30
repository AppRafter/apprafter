// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Fixed literal inputs throughout: the formatter only ever sees the clock a screen passes,
// so the tests never read a wall clock and never assert one.
import { describe, expect, test } from 'bun:test';
import { relativeAge } from './ages';

describe('relativeAge', () => {
  test('subsecond is just now, whole seconds count', () => {
    const at = 1_700_000_000_000;
    expect(relativeAge(at, at)).toBe('just now');
    expect(relativeAge(at, at + 999)).toBe('just now');
    expect(relativeAge(at, at + 42_000)).toBe('42 s ago');
  });

  test('whole minutes', () => {
    const at = 1_700_000_000_000;
    expect(relativeAge(at, at + 60_000)).toBe('1 min ago');
    expect(relativeAge(at, at + 90_000)).toBe('1 min ago');
    expect(relativeAge(at, at + 125_000)).toBe('2 min ago');
  });

  test('whole hours', () => {
    const at = 1_700_000_000_000;
    expect(relativeAge(at, at + 3_600_000)).toBe('1 h ago');
    expect(relativeAge(at, at + 23 * 3_600_000)).toBe('23 h ago');
  });

  test('whole days beyond', () => {
    const at = 1_700_000_000_000;
    expect(relativeAge(at, at + 86_400_000)).toBe('1 d ago');
    expect(relativeAge(at, at + 3 * 86_400_000)).toBe('3 d ago');
  });

  test('a future clock skew clamps to just now', () => {
    const now = 1_700_000_000_000;
    expect(relativeAge(now + 5_000, now)).toBe('just now');
  });

  test('a non-finite input is unknown, not 0; epoch 0 is a valid instant', () => {
    const now = 1_700_000_000_000;
    expect(relativeAge(Number.NaN, now)).toBe('unknown');
    expect(relativeAge(now, Number.NaN)).toBe('unknown');
    expect(relativeAge(Number.POSITIVE_INFINITY, now)).toBe('unknown');
    expect(relativeAge(0, 86_400_000)).toBe('1 d ago');
  });
});
