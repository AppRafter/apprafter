// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Scalar formatter facts on literal numbers only — never a report, Line or envelope fixture.
// The formatter is display-only unit conversion: a component-level overcommit story needs a
// future Rust scene, and a negative scalar here is not that proof.
import { expect, test } from 'bun:test';
import { formatBytes, formatCpu } from './resourceQuantity';

test('cpu zero and whole milli render as whole cores', () => {
  expect(formatCpu(0)).toBe('0 cores');
  expect(formatCpu(1000)).toBe('1 cores');
  expect(formatCpu(2000)).toBe('2 cores');
});

test('cpu fractions keep up to three decimals and negatives keep their sign', () => {
  expect(formatCpu(413)).toBe('0.413 cores');
  expect(formatCpu(1487)).toBe('1.487 cores');
  expect(formatCpu(-1500)).toBe('-1.5 cores');
});

test('bytes stay in B or KiB while the count stays visible', () => {
  expect(formatBytes(0)).toBe('0 B');
  expect(formatBytes(5)).toBe('5 B');
  expect(formatBytes(512)).toBe('512 B');
  expect(formatBytes(1024)).toBe('1 KiB');
  expect(formatBytes(1536)).toBe('1.5 KiB');
});

test('bytes scale through MiB and GiB at up to two decimals', () => {
  expect(formatBytes(2097152)).toBe('2 MiB');
  expect(formatBytes(838860800)).toBe('800 MiB');
  expect(formatBytes(1288489984)).toBe('1.2 GiB');
  expect(formatBytes(11567756288)).toBe('10.77 GiB');
});

test('bytes reach the higher IEC tiers and stop at EiB', () => {
  expect(formatBytes(1024 ** 4)).toBe('1 TiB');
  expect(formatBytes(1024 ** 5)).toBe('1 PiB');
  expect(formatBytes(1024 ** 6)).toBe('1 EiB');
  expect(formatBytes(1024 ** 7)).toBe('1,024 EiB');
});

test('negative bytes keep their sign in every unit', () => {
  expect(formatBytes(-5)).toBe('-5 B');
  expect(formatBytes(-2048)).toBe('-2 KiB');
  expect(formatBytes(-1288489984)).toBe('-1.2 GiB');
});

test('a null fact is an em dash for both units, never a zero claim', () => {
  expect(formatCpu(null)).toBe('—');
  expect(formatBytes(null)).toBe('—');
});

test('a nonfinite fact is unknown for both units, never coerced', () => {
  expect(formatCpu(Number.NaN)).toBe('unknown');
  expect(formatCpu(Number.POSITIVE_INFINITY)).toBe('unknown');
  expect(formatBytes(Number.NaN)).toBe('unknown');
  expect(formatBytes(Number.NEGATIVE_INFINITY)).toBe('unknown');
});
