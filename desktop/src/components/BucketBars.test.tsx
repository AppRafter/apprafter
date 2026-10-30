// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The bucket bars are proven against the generated Core fixture pack only, narrowed through the
// same guarded read as the table. Displayed numbers must be the core totals themselves — never a
// bucket sum — and the only arithmetic under test is the pure drawing geometry of request
// shares, computed here from the same wire facts the component reads.
import { expect, test } from 'bun:test';
import { render, screen } from '@testing-library/react';
import type { TopReport } from '../ipc/generated/TopReport';
import { type TopFixtureId, topFixture } from '../ipc/mock/d5-fixtures';
import { BucketBars } from './BucketBars';
import { formatBytes, formatCpu } from './resourceQuantity';

const MEASURED: TopFixtureId = 'top-measured-with-other';
const UNMEASURED: TopFixtureId = 'top-unmeasured-with-other';

function topReportOf(id: TopFixtureId): TopReport {
  const read = topFixture(id);
  if (read.report === null) throw new Error(`${id} answers a report`);
  if (read.report.status !== 'report') throw new Error(`${id} is a report`);
  return read.report.report;
}

test('three resource rows share one four-bucket legend and the requests-not-capacity phrase', () => {
  const report = topReportOf(MEASURED);
  const { container } = render(<BucketBars report={report} />);
  const legend = container.querySelector('.resource-bars-legend');
  if (legend === null) throw new Error('the bars carry a shared legend');
  expect(Array.from(legend.querySelectorAll('li')).map((item) => item.textContent)).toEqual([
    'Platform',
    'Integrated',
    'Applications',
    'Other',
  ]);
  const rows = container.querySelectorAll('[data-resource]');
  expect(Array.from(rows).map((row) => row.getAttribute('data-resource'))).toEqual([
    'cpu',
    'memory',
    'disk',
  ]);
  expect(container.textContent).toContain('Request shares, not capacity');
});

test('displayed request and use numbers are the core totals, not a bucket sum', () => {
  const report = topReportOf(MEASURED);
  const { container } = render(<BucketBars report={report} />);
  const cpu = container.querySelector('[data-resource="cpu"]');
  if (cpu === null) throw new Error('the cpu row renders');
  const cpuNumbers = cpu.querySelector('.resource-bar-numbers');
  if (cpuNumbers === null) throw new Error('the cpu row shows its numbers');
  expect(cpuNumbers.textContent).toContain('0.475 cores');
  expect(cpuNumbers.textContent).toContain('0.012 cores');
  const memory = container.querySelector('[data-resource="memory"]');
  if (memory === null) throw new Error('the memory row renders');
  const memoryNumbers = memory.querySelector('.resource-bar-numbers');
  if (memoryNumbers === null) throw new Error('the memory row shows its numbers');
  expect(memoryNumbers.textContent).toContain(formatBytes(report.total.memRequest));
  expect(memoryNumbers.textContent).toContain(formatBytes(report.total.memUse));
  const disk = container.querySelector('[data-resource="disk"]');
  if (disk === null) throw new Error('the disk row renders');
  const diskNumbers = disk.querySelector('.resource-bar-numbers');
  if (diskNumbers === null) throw new Error('the disk row shows its numbers');
  expect(diskNumbers.textContent).toContain('0 B');
  expect(diskNumbers.textContent).toContain('2 MiB');
});

test('request segment widths are the pure geometry of each bucket share, other included', () => {
  const report = topReportOf(MEASURED);
  const { container } = render(<BucketBars report={report} />);
  const cpu = container.querySelector('[data-resource="cpu"]');
  if (cpu === null) throw new Error('the cpu row renders');
  const track = cpu.querySelector('.resource-bar-track');
  if (track === null) throw new Error('the cpu row has a track');
  const segments = Array.from(track.querySelectorAll<HTMLElement>('[data-bucket]'));
  const [platform, integrated, applications, other] = report.buckets.map(
    (entry) => entry.totals.cpuRequest,
  );
  if (
    platform === undefined ||
    integrated === undefined ||
    applications === undefined ||
    other === undefined
  ) {
    throw new Error('four wire buckets carry the cpu requests');
  }
  const scale = Math.max(report.total.cpuRequest, report.total.cpuUse ?? 0);
  if (scale <= 0) throw new Error('the measured fixture has a positive cpu scale');
  const width = (milli: number) => `${Math.min(100, (milli / scale) * 100)}%`;
  expect(
    segments.map((segment) => [segment.getAttribute('data-bucket'), segment.style.width]),
  ).toEqual([
    ['platform', width(platform)],
    ['integrated', width(integrated)],
    ['applications', width(applications)],
    ['other', width(other)],
  ]);
});

test('unmeasured rows draw requests only, carry the source reasons and never a use tick', () => {
  const report = topReportOf(UNMEASURED);
  const { container } = render(<BucketBars report={report} />);
  expect(container.querySelectorAll('[data-tick]')).toHaveLength(0);
  const cpu = container.querySelector('[data-resource="cpu"]');
  if (cpu === null) throw new Error('the cpu row renders');
  expect(cpu.textContent).toContain(formatCpu(report.total.cpuRequest));
  const cpuMemReason = report.cpuMemAbsent;
  if (cpuMemReason === null) throw new Error('the unmeasured fixture carries the shared reason');
  const diskReason = report.diskAbsent;
  if (diskReason === null) throw new Error('the unmeasured fixture carries the disk reason');
  expect(screen.getAllByText(cpuMemReason)).toHaveLength(2);
  expect(screen.getAllByText(diskReason)).toHaveLength(1);
});

test('zero disk requests with a measured use still draw the tick and the use value', () => {
  const report = topReportOf(MEASURED);
  const { container } = render(<BucketBars report={report} />);
  const disk = container.querySelector('[data-resource="disk"]');
  if (disk === null) throw new Error('the disk row renders');
  const track = disk.querySelector('.resource-bar-track');
  if (track === null) throw new Error('the disk row has a track');
  const segments = Array.from(track.querySelectorAll<HTMLElement>('[data-bucket]'));
  expect(segments.map((segment) => segment.style.width)).toEqual(['0%', '0%', '0%', '0%']);
  const tick = track.querySelector<HTMLElement>('[data-tick]');
  if (tick === null) throw new Error('a measured disk use draws its tick');
  const use = report.total.diskUse;
  if (use === null) throw new Error('the measured fixture answers the disk use');
  const scale = Math.max(report.total.diskRequest, use);
  expect(tick.style.left).toBe(`${Math.min(100, (use / scale) * 100)}%`);
  expect(disk.textContent).toContain('2 MiB');
});

test('the measured report shows its unscheduled-pod fact as reported', () => {
  const report = topReportOf(MEASURED);
  render(<BucketBars report={report} />);
  expect(screen.getByText(`Unscheduled pods: ${report.unscheduled}`)).toBeTruthy();
});

test('the other bucket is explained by the namespaces the core listed', () => {
  const report = topReportOf(MEASURED);
  render(<BucketBars report={report} />);
  expect(screen.getByText(`Other namespaces: ${report.otherNamespaces.join(', ')}`)).toBeTruthy();
});

test('rendering owns a pack-fresh copy and leaves the report byte-identical', () => {
  const report = topReportOf(MEASURED);
  const before = structuredClone(report);
  const { container } = render(<BucketBars report={report} />);
  expect(container.textContent).toContain('Request shares, not capacity');
  expect(container.textContent).not.toMatch(/\bapprafter\s/i);
  expect(report).toEqual(before);
});
