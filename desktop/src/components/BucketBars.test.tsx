// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The bucket bars are proven against the generated Core fixture packs only, narrowed through
// the same guarded reads as the screens (the d5 selector for its ids, closed-key lookups for
// the matrix and overview packs' own ids). Displayed numbers must be the wire facts themselves
// — never a bucket sum, never an invented aggregate — and the only arithmetic under test is
// pure drawing geometry: request segments as shares of the total requested, and the measured
// graphic as in use against allocatable (Core's free is allocatable minus in use), plus the
// node-sum rule: capacity and allocatable always sum, use and free sum only when every listed
// node was measured. Both themes' bucket cues are pinned against the token file, so no bucket
// is ever identifiable by color alone.
import { describe, expect, test } from 'bun:test';
import { join } from 'node:path';
import { render, screen } from '@testing-library/react';
import { D5_MATRIX_FIXTURES } from '../ipc/generated/fixtures/d5-matrix';
import { H1_SCREEN_FIXTURES } from '../ipc/generated/fixtures/h1-screens';
import type { Line } from '../ipc/generated/Line';
import type { TopReport } from '../ipc/generated/TopReport';
import { type TopFixtureId, topFixture } from '../ipc/mock/d5-fixtures';
import { effectiveProperties } from '../test/css-vars';
import { BucketBars } from './BucketBars';
import { formatBytes, formatCpu } from './resourceQuantity';

const MEASURED: TopFixtureId = 'top-measured-with-other';
const UNMEASURED: TopFixtureId = 'top-unmeasured-with-other';
const MIXED: TopFixtureId = 'top-multi-node-second-unmeasured';

/** A closed-key read of the matrix pack's own top map: a typo fails to compile, never invents. */
function matrixTopReport(id: keyof typeof D5_MATRIX_FIXTURES.top): TopReport {
  const read = D5_MATRIX_FIXTURES.top[id];
  if (read.report === null) throw new Error(`${id} answers a report`);
  if (read.report.status !== 'report') throw new Error(`${id} is a report`);
  return structuredClone(read.report.report);
}

/** A closed-key read of the overview pack's own top map, cloned like every selector. */
function overviewTopReport(id: keyof typeof H1_SCREEN_FIXTURES.top): TopReport {
  const read = H1_SCREEN_FIXTURES.top[id];
  if (read.report === null) throw new Error(`${id} answers a report`);
  if (read.report.status !== 'report') throw new Error(`${id} is a report`);
  return structuredClone(read.report.report);
}

function topReportOf(id: TopFixtureId): TopReport {
  const read = topFixture(id);
  if (read.report === null) throw new Error(`${id} answers a report`);
  if (read.report.status !== 'report') throw new Error(`${id} is a report`);
  return read.report.report;
}

/** The same sum the component draws, recomputed here from the wire nodes. */
function sumOf(lines: readonly Line[]): {
  capacity: number;
  allocatable: number;
  inUse: number | null;
  free: number | null;
} {
  let capacity = 0;
  let allocatable = 0;
  let inUse: number | null = 0;
  let free: number | null = 0;
  for (const line of lines) {
    capacity += line.capacity;
    allocatable += line.allocatable;
    if (line.inUse !== null && line.free !== null) {
      if (inUse !== null) inUse += line.inUse;
      if (free !== null) free += line.free;
    } else {
      inUse = null;
      free = null;
    }
  }
  return { capacity, allocatable, inUse, free };
}

/** Left-side measured usage line shown beside the resource name. */
function usageLine(
  sum: ReturnType<typeof sumOf>,
  format: (value: number | null) => string,
): string {
  return sum.inUse === null
    ? `— / ${format(sum.allocatable)} in use`
    : `${format(sum.inUse)} / ${format(sum.allocatable)} in use`;
}

/** Right-side requested + free numbers shown on each resource header. */
function rightLine(
  requested: number,
  sum: ReturnType<typeof sumOf>,
  format: (value: number | null) => string,
): string {
  return `${format(requested)} requested · ${sum.free === null ? '—' : format(sum.free)} free`;
}

/** Geometry clamped into [0, 100]%. */
const sharePct = (value: number, scale: number): string =>
  `${scale > 0 ? Math.min(100, Math.max(0, (value / scale) * 100)) : 0}%`;

function rowElements(container: HTMLElement): HTMLElement[] {
  return Array.from(container.querySelectorAll('.resource-bar-row[data-resource]'));
}

const rowByKey = (container: HTMLElement, key: 'cpu' | 'memory' | 'disk'): HTMLElement => {
  const row = container.querySelector<HTMLElement>(`.resource-bar-row[data-resource="${key}"]`);
  if (row === null) throw new Error(`the ${key} row renders`);
  return row;
};

const usageOf = (row: HTMLElement): string =>
  row.querySelector('.resource-bar-usage')?.textContent ?? '';

const numbersOf = (row: HTMLElement): string =>
  row.querySelector('.resource-bar-numbers')?.textContent ?? '';

const tickLeftOf = (row: HTMLElement): string | null =>
  row.querySelector<HTMLElement>('.resource-bar-tick[data-tick="in-use"]')?.style.left ?? null;

const diskFillWidthOf = (row: HTMLElement): string | null =>
  row.querySelector<HTMLElement>('.resource-bar-disk-fill')?.style.width ?? null;

const BUCKET_NAMES = ['Platform', 'Integrated', 'Applications', 'Other'] as const;

test('renders a unified legend with In use and three compact resource rows in order', () => {
  const report = topReportOf(MEASURED);
  const { container } = render(<BucketBars report={report} />);
  const bars = container.querySelector('.resource-bars');
  if (bars === null) throw new Error('the bars render');
  expect(container.querySelector('.resource-measured')).toBeNull();
  const legend = container.querySelector('.resource-bars-legend');
  if (legend === null) throw new Error('the bars carry a shared legend');
  expect(Array.from(legend.querySelectorAll('li')).map((item) => item.textContent)).toEqual([
    'Platform',
    'Integrated',
    'Applications',
    'Other',
    'In use',
  ]);
  const rows = rowElements(container);
  expect(rows.map((row) => row.getAttribute('data-resource'))).toEqual(['cpu', 'memory', 'disk']);
});

test('each resource header displays in-use/allocatable left, requested/free right, and full metrics in title', () => {
  const report = topReportOf(MEASURED);
  const { container } = render(<BucketBars report={report} />);
  const node = report.nodes[0];
  if (node === undefined) throw new Error('the measured fixture lists a node');
  const specs = [
    {
      key: 'cpu' as const,
      sum: sumOf([node.cpu]),
      requested: report.total.cpuRequest,
      usedByPods: report.total.cpuUse,
      format: formatCpu,
    },
    {
      key: 'memory' as const,
      sum: sumOf([node.memory]),
      requested: report.total.memRequest,
      usedByPods: report.total.memUse,
      format: formatBytes,
    },
    {
      key: 'disk' as const,
      sum: sumOf([node.disk]),
      requested: report.total.diskRequest,
      usedByPods: report.total.diskUse,
      format: formatBytes,
    },
  ];
  for (const spec of specs) {
    const row = rowByKey(container, spec.key);
    expect(usageOf(row)).toBe(usageLine(spec.sum, spec.format));
    expect(numbersOf(row)).toBe(rightLine(spec.requested, spec.sum, spec.format));
    const title = row.getAttribute('title') ?? '';
    expect(title).toContain(`capacity ${spec.format(spec.sum.capacity)}`);
    expect(title).toContain(`allocatable ${spec.format(spec.sum.allocatable)}`);
    expect(title).toContain(`requested ${spec.format(spec.requested)}`);
    expect(title).toContain(`used by pods ${spec.format(spec.usedByPods)}`);
    expect(title).toContain(`in use ${spec.format(spec.sum.inUse)}`);
    expect(title).toContain(`free ${spec.format(spec.sum.free)}`);
  }
});

test('request segment widths and the in-use tick share one max(allocatable, requested) horizontal scale', () => {
  const report = topReportOf(MEASURED);
  const { container } = render(<BucketBars report={report} />);
  const node = report.nodes[0];
  if (node === undefined) throw new Error('the measured fixture lists a node');
  const cpu = rowByKey(container, 'cpu');
  const cpuScale = Math.max(node.cpu.allocatable, report.total.cpuRequest);
  const cpuSegs = Array.from(cpu.querySelectorAll<HTMLElement>('.resource-bar-seg[data-bucket]'));
  const expectedCpu = report.buckets
    .filter((entry) => entry.totals.cpuRequest > 0)
    .map((entry) => [entry.bucket, sharePct(entry.totals.cpuRequest, cpuScale)]);
  expect(
    cpuSegs.map((segment) => [segment.getAttribute('data-bucket'), segment.style.width]),
  ).toEqual(expectedCpu);
  expect(tickLeftOf(cpu)).toBe(sharePct(node.cpu.inUse ?? 0, cpuScale));

  const mem = rowByKey(container, 'memory');
  const memScale = Math.max(node.memory.allocatable, report.total.memRequest);
  expect(tickLeftOf(mem)).toBe(sharePct(node.memory.inUse ?? 0, memScale));
});

test('disk renders neutral in-use fill and tick when diskRequest is zero, and omits empty breakdown', () => {
  const report = topReportOf(MEASURED);
  if (report.total.diskRequest !== 0) {
    throw new Error('the measured fixture has zero disk requests');
  }
  const node = report.nodes[0];
  if (node === undefined) throw new Error('the measured fixture lists a node');
  const { container } = render(<BucketBars report={report} />);
  const disk = rowByKey(container, 'disk');
  expect(disk.querySelectorAll('.resource-bar-seg')).toHaveLength(0);
  expect(disk.querySelector('ul.resource-bar-breakdown')).toBeNull();
  const expectedFill = sharePct(node.disk.inUse ?? 0, node.disk.allocatable);
  expect(diskFillWidthOf(disk)).toBe(expectedFill);
  expect(tickLeftOf(disk)).toBe(expectedFill);
});

test('each row with requests names and numbers only its non-zero bucket breakdown', () => {
  const report = topReportOf(MEASURED);
  const { container } = render(<BucketBars report={report} />);
  for (const key of ['cpu', 'memory', 'disk'] as const) {
    const row = rowByKey(container, key);
    const active = report.buckets.flatMap((entry, index) => {
      const value =
        key === 'cpu'
          ? entry.totals.cpuRequest
          : key === 'memory'
            ? entry.totals.memRequest
            : entry.totals.diskRequest;
      return value > 0 ? [{ entry, index, value }] : [];
    });
    const breakdown = row.querySelector('ul.resource-bar-breakdown');
    if (active.length === 0) {
      expect(breakdown).toBeNull();
      continue;
    }
    if (breakdown === null) throw new Error(`the ${key} row shows its breakdown`);
    expect(breakdown.getAttribute('aria-label')).toBe(
      {
        cpu: 'CPU requests by bucket',
        memory: 'Memory requests by bucket',
        disk: 'Disk requests by bucket',
      }[key],
    );
    const items = Array.from(breakdown.querySelectorAll('li'));
    expect(items.map((item) => item.getAttribute('data-bucket'))).toEqual(
      active.map((a) => a.entry.bucket),
    );
    const format = key === 'cpu' ? formatCpu : formatBytes;
    expect(items.map((item) => item.textContent)).toEqual(
      active.map((a) => `${BUCKET_NAMES[a.index]} ${format(a.value)}`),
    );
  }
});

test('a fully unmeasured read draws no tick or disk fill, dashes use and free, and shows deduplicated reasons', () => {
  const report = topReportOf(UNMEASURED);
  const cpuMemReason = report.cpuMemAbsent;
  if (cpuMemReason === null) throw new Error('the unmeasured fixture carries the shared reason');
  const diskReason = report.diskAbsent;
  if (diskReason === null) throw new Error('the unmeasured fixture carries the disk reason');
  const { container } = render(<BucketBars report={report} />);
  const node = report.nodes[0];
  if (node === undefined) throw new Error('the unmeasured fixture lists a node');
  const rows = rowElements(container);
  const specs = [
    { sum: sumOf([node.cpu]), req: report.total.cpuRequest, format: formatCpu },
    { sum: sumOf([node.memory]), req: report.total.memRequest, format: formatBytes },
    { sum: sumOf([node.disk]), req: report.total.diskRequest, format: formatBytes },
  ];
  for (const [index, row] of rows.entries()) {
    const spec = specs[index];
    if (spec === undefined) throw new Error('three resource rows');
    expect(usageOf(row)).toBe(usageLine(spec.sum, spec.format));
    expect(numbersOf(row)).toBe(rightLine(spec.req, spec.sum, spec.format));
    expect(spec.sum.inUse).toBeNull();
    expect(tickLeftOf(row)).toBeNull();
    expect(diskFillWidthOf(row)).toBeNull();
  }
  expect(screen.getAllByText(`CPU and memory: ${cpuMemReason}`)).toHaveLength(1);
  expect(screen.getAllByText(`Disk: ${diskReason}`)).toHaveLength(1);
});

test('a partially measured read labels the limit instead of summing unknown nodes as zero', () => {
  const report = topReportOf(MIXED);
  if (report.nodes.length !== 2) throw new Error('the mixed fixture lists two nodes');
  const [first, second] = report.nodes;
  if (first === undefined || second === undefined) throw new Error('the mixed fixture lists nodes');
  const { container } = render(<BucketBars report={report} />);
  const limit = 'not measured on 1 of 2 nodes';
  expect(screen.getByText(`CPU and memory: in use and free not summed — ${limit}`)).toBeDefined();
  for (const key of ['cpu', 'memory'] as const) {
    const row = rowByKey(container, key);
    const sum = sumOf([first[key], second[key]]);
    const format = key === 'cpu' ? formatCpu : formatBytes;
    const req = key === 'cpu' ? report.total.cpuRequest : report.total.memRequest;
    expect(sum.inUse).toBeNull();
    expect(usageOf(row)).toBe(usageLine(sum, format));
    expect(numbersOf(row)).toBe(rightLine(req, sum, format));
    expect(tickLeftOf(row)).toBeNull();
  }
  // Disk was measured on both nodes, so its sums stand and its fill + tick draw.
  expect(screen.queryByText(/Disk: /)).toBeNull();
  const diskRow = rowByKey(container, 'disk');
  const diskSum = sumOf([first.disk, second.disk]);
  expect(usageOf(diskRow)).toBe(usageLine(diskSum, formatBytes));
  expect(numbersOf(diskRow)).toBe(rightLine(report.total.diskRequest, diskSum, formatBytes));
  const diskShare = sharePct(diskSum.inUse ?? 0, diskSum.allocatable);
  expect(diskFillWidthOf(diskRow)).toBe(diskShare);
  expect(tickLeftOf(diskRow)).toBe(diskShare);
});

test('an overcommitted read clamps bar geometry while keeping negative free verbatim', () => {
  const report = overviewTopReport('top-cpu-overcommitted');
  const node = report.nodes[0];
  if (node === undefined) throw new Error('the overcommitted fixture lists a node');
  if (node.cpu.free === null || node.cpu.free >= 0) {
    throw new Error('the overcommitted fixture carries a negative cpu free');
  }
  const { container } = render(<BucketBars report={report} />);
  const cpuRow = rowByKey(container, 'cpu');
  const cpuSum = sumOf([node.cpu]);
  const denom = Math.max(cpuSum.allocatable, report.total.cpuRequest);
  expect(tickLeftOf(cpuRow)).toBe(sharePct(node.cpu.inUse ?? 0, denom));
  expect(usageOf(cpuRow)).toBe(usageLine(cpuSum, formatCpu));
  expect(numbersOf(cpuRow)).toBe(rightLine(report.total.cpuRequest, cpuSum, formatCpu));
  expect(numbersOf(cpuRow)).toContain(formatCpu(node.cpu.free));
  expect(numbersOf(cpuRow)).toContain('-');
});

test('a metrics join miss with no named reason leaves bare dashes and writes no wording of its own', () => {
  const report = matrixTopReport('top-metrics-name-mismatch');
  if (report.cpuMemAbsent !== null) throw new Error('the join miss names no cpu or memory reason');
  const { container } = render(<BucketBars report={report} />);
  for (const key of ['cpu', 'memory'] as const) {
    const row = rowByKey(container, key);
    expect(usageOf(row)).toContain('— /');
    expect(numbersOf(row)).toContain('— free');
    expect(tickLeftOf(row)).toBeNull();
  }
  expect(container.textContent).not.toContain('not measured');
  expect(container.textContent).not.toContain('not summed');
  const node = report.nodes[0];
  if (node === undefined) throw new Error('the join-miss fixture lists a node');
  const diskRow = rowByKey(container, 'disk');
  const diskSum = sumOf([node.disk]);
  expect(usageOf(diskRow)).toBe(usageLine(diskSum, formatBytes));
  expect(tickLeftOf(diskRow)).toBe(sharePct(node.disk.inUse ?? 0, node.disk.allocatable));
});

test('a zero-capacity read keeps its zeros, draws no tick or fill, and never a dash or unknown', () => {
  const report = matrixTopReport('top-zero-capacity');
  const node = report.nodes[0];
  if (node === undefined) throw new Error('the zero-capacity fixture lists a node');
  const { container } = render(<BucketBars report={report} />);
  const rows = rowElements(container);
  const lines = [node.cpu, node.memory, node.disk];
  const reqs = [report.total.cpuRequest, report.total.memRequest, report.total.diskRequest];
  const formats = [formatCpu, formatBytes, formatBytes] as const;
  for (const [index, row] of rows.entries()) {
    const line = lines[index];
    const req = reqs[index];
    const format = formats[index];
    if (line === undefined || req === undefined || format === undefined) {
      throw new Error('three wire lines');
    }
    const sum = sumOf([line]);
    expect(usageOf(row)).toBe(usageLine(sum, format));
    expect(numbersOf(row)).toBe(rightLine(req, sum, format));
    expect(tickLeftOf(row)).toBeNull();
    expect(diskFillWidthOf(row)).toBeNull();
    expect(usageOf(row).includes('—')).toBe(false);
    expect(numbersOf(row).includes('—')).toBe(false);
    expect(numbersOf(row)).not.toContain('unknown');
    expect(numbersOf(row)).not.toContain('NaN');
  }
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
  for (const report of [topReportOf(MEASURED), topReportOf(MIXED)]) {
    const before = structuredClone(report);
    const { container } = render(<BucketBars report={report} />);
    expect(container.textContent).not.toMatch(/\bapprafter\s/i);
    expect(report).toEqual(before);
    container.remove();
  }
});

describe('bucket cues name platform and other without color, in both themes', () => {
  const read = (relative: string) => Bun.file(join(import.meta.dir, relative)).text();

  test('the cue rules group the segment, the legend key and the breakdown swatch', async () => {
    const flat = (await read('../styles/components.css')).replace(/\s+/g, ' ');
    expect(
      flat.includes(
        '.resource-bar-seg[data-bucket="platform"], .resource-legend-key[data-bucket="platform"]::before, .resource-bar-breakdown li[data-bucket="platform"]::before { background-color: var(--seg-platform); background-image: radial-gradient(circle, var(--surface-2)',
      ),
    ).toBe(true);
    expect(
      flat.includes(
        '.resource-bar-seg[data-bucket="other"], .resource-legend-key[data-bucket="other"]::before, .resource-bar-breakdown li[data-bucket="other"]::before { background-color: var(--fg-faint); background-image: repeating-linear-gradient(',
      ),
    ).toBe(true);
    expect(flat.includes('.resource-bar-tick {')).toBe(true);
    expect(flat.includes('background: var(--fg);')).toBe(true);
  });

  test.each(['dark', 'light'] as const)('the %s theme keeps every cue visible', async (theme) => {
    const tokens = await read('../styles/tokens.css');
    const props = effectiveProperties(tokens, theme);
    const platform = props.get('--seg-platform');
    const holes = props.get('--surface-2');
    const other = props.get('--fg-faint');
    const tick = props.get('--fg');
    expect(platform).toBeDefined();
    expect(holes).toBeDefined();
    expect(other).toBeDefined();
    expect(tick).toBeDefined();
    // Platform's dotted holes punch through its fill in this theme's own values.
    expect(platform).not.toBe(holes);
    // Platform's fill differs from Other's base, so stripe and dot never read as the same swatch.
    expect(platform).not.toBe(other);
    // The vertical in-use tick reads clearly against the track background.
    expect(tick).not.toBe(holes);
  });
});
