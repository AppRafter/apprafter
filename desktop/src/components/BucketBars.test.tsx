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

/** The labelled numbers line the component must show for one summed resource. */
function numbersLine(
  sum: ReturnType<typeof sumOf>,
  format: (value: number | null) => string,
): string {
  return `capacity ${format(sum.capacity)} · allocatable ${format(sum.allocatable)} · in use ${
    sum.inUse === null ? '—' : format(sum.inUse)
  } · free ${sum.free === null ? '—' : format(sum.free)}`;
}

/** The measured graphic's one honest geometry: in use against allocatable, clamped. */
const sharePct = (inUse: number, allocatable: number): string =>
  `${Math.min(100, Math.max(0, (inUse / allocatable) * 100))}%`;

/** The measured section's resource rows, in wire order. */
function measuredRowElements(): HTMLElement[] {
  const section = screen.getByRole('region', { name: 'Measured node facts' });
  return Array.from(section.querySelectorAll('[data-resource]')) as HTMLElement[];
}

const numbersOf = (row: HTMLElement): string =>
  row.querySelector('.resource-measured-numbers')?.textContent ?? '';

const fillWidthOf = (row: HTMLElement): string | null =>
  row.querySelector<HTMLElement>('.resource-measured-fill')?.style.width ?? null;

const BUCKET_NAMES = ['Platform', 'Integrated', 'Applications', 'Other'] as const;

test('the measured graphic leads, and the request rows share one four-bucket legend', () => {
  const report = topReportOf(MEASURED);
  const { container } = render(<BucketBars report={report} />);
  const bars = container.querySelector('.resource-bars');
  if (bars === null) throw new Error('the bars render');
  // Measured use/free leads; the request half follows, visibly separate.
  const measured = bars.querySelector('.resource-measured');
  const firstRequest = bars.querySelector('.resource-bar-row');
  if (measured === null || firstRequest === null) throw new Error('both halves render');
  expect(bars.firstElementChild).toBe(measured);
  expect(
    measured.compareDocumentPosition(firstRequest) & Node.DOCUMENT_POSITION_FOLLOWING,
  ).toBeTruthy();
  const legend = container.querySelector('.resource-bars-legend');
  if (legend === null) throw new Error('the bars carry a shared legend');
  expect(Array.from(legend.querySelectorAll('li')).map((item) => item.textContent)).toEqual([
    'Platform',
    'Integrated',
    'Applications',
    'Other',
  ]);
  const rows = container.querySelectorAll('.resource-bar-row[data-resource]');
  expect(Array.from(rows).map((row) => row.getAttribute('data-resource'))).toEqual([
    'cpu',
    'memory',
    'disk',
  ]);
  expect(container.textContent).toContain('Requested by bucket');
  expect(container.textContent).toContain('not capacity');
});

test('displayed request and pod-use numbers are the core totals, with each basis named', () => {
  const report = topReportOf(MEASURED);
  const { container } = render(<BucketBars report={report} />);
  const cpu = container.querySelector('.resource-bar-row[data-resource="cpu"]');
  if (cpu === null) throw new Error('the cpu row renders');
  const cpuNumbers = cpu.querySelector('.resource-bar-numbers');
  if (cpuNumbers === null) throw new Error('the cpu row shows its numbers');
  expect(cpuNumbers.textContent).toBe(
    `requested ${formatCpu(report.total.cpuRequest)} · used by pods ${formatCpu(report.total.cpuUse)}`,
  );
  const memory = container.querySelector('.resource-bar-row[data-resource="memory"]');
  if (memory === null) throw new Error('the memory row renders');
  expect(memory.querySelector('.resource-bar-numbers')?.textContent).toBe(
    `requested ${formatBytes(report.total.memRequest)} · used by pods ${formatBytes(report.total.memUse)}`,
  );
  const disk = container.querySelector('.resource-bar-row[data-resource="disk"]');
  if (disk === null) throw new Error('the disk row renders');
  expect(disk.querySelector('.resource-bar-numbers')?.textContent).toBe(
    `requested ${formatBytes(report.total.diskRequest)} · used by pods ${formatBytes(report.total.diskUse)}`,
  );
});

test('request segment widths are each bucket as a share of the total requested, other included', () => {
  const report = topReportOf(MEASURED);
  const { container } = render(<BucketBars report={report} />);
  const cpu = container.querySelector('.resource-bar-row[data-resource="cpu"]');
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
  const scale = report.total.cpuRequest;
  if (scale <= 0) throw new Error('the measured fixture has a positive cpu request total');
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

test('each row names and numbers its own request-by-bucket breakdown', () => {
  const report = topReportOf(MEASURED);
  const { container } = render(<BucketBars report={report} />);
  for (const key of ['cpu', 'memory', 'disk'] as const) {
    const row = container.querySelector(`.resource-bar-row[data-resource="${key}"]`);
    if (row === null) throw new Error(`the ${key} row renders`);
    const breakdown = row.querySelector('ul.resource-bar-breakdown');
    if (breakdown === null) throw new Error(`the ${key} row shows its breakdown`);
    expect(breakdown.getAttribute('aria-label')).toBe(
      {
        cpu: 'CPU requests by bucket',
        memory: 'Memory requests by bucket',
        disk: 'Disk requests by bucket',
      }[key],
    );
    const items = Array.from(breakdown.querySelectorAll('li'));
    expect(items.map((item) => item.getAttribute('data-bucket'))).toEqual([
      'platform',
      'integrated',
      'applications',
      'other',
    ]);
    const format = key === 'cpu' ? formatCpu : formatBytes;
    expect(items.map((item) => item.textContent)).toEqual(
      report.buckets.map((entry, index) => {
        const name = BUCKET_NAMES[index];
        if (name === undefined) throw new Error('four named buckets');
        const request =
          key === 'cpu'
            ? entry.totals.cpuRequest
            : key === 'memory'
              ? entry.totals.memRequest
              : entry.totals.diskRequest;
        return `${name} ${format(request)}`;
      }),
    );
  }
});

test('the measured graphic draws in use against allocatable, with every fact labelled', () => {
  const report = topReportOf(MEASURED);
  if (report.nodes.length !== 1) throw new Error('the measured fixture lists one node');
  const node = report.nodes[0];
  if (node === undefined) throw new Error('the measured fixture lists a node');
  render(<BucketBars report={report} />);
  expect(
    screen.getByText(
      `Measured use and free — shares of each resource's allocatable, summed over the read's 1 node`,
    ),
  ).toBeDefined();
  const rows = measuredRowElements();
  expect(rows.map((row) => row.querySelector('.resource-measured-name')?.textContent)).toEqual([
    'CPU',
    'Memory',
    'Disk',
  ]);
  const sums = [sumOf([node.cpu]), sumOf([node.memory]), sumOf([node.disk])] as const;
  const formats = [formatCpu, formatBytes, formatBytes] as const;
  for (const [index, row] of rows.entries()) {
    const sum = sums[index];
    const format = formats[index];
    if (sum === undefined || format === undefined) throw new Error('three resource rows');
    expect(numbersOf(row)).toBe(numbersLine(sum, format));
  }
  // The graphic is in use as a share of allocatable — the track, not a value claim.
  expect(fillWidthOf(rows[0] as HTMLElement)).toBe(
    sharePct(node.cpu.inUse ?? 0, node.cpu.allocatable),
  );
  expect(fillWidthOf(rows[1] as HTMLElement)).toBe(
    sharePct(node.memory.inUse ?? 0, node.memory.allocatable),
  );
  expect(fillWidthOf(rows[2] as HTMLElement)).toBe(
    sharePct(node.disk.inUse ?? 0, node.disk.allocatable),
  );
  // A fully measured read carries no limit footnote: the sums stand for all listed nodes.
  expect(screen.queryByText(/not summed/)).toBeNull();
});

test('a fully unmeasured read draws no graphic, dashes use and free, and shows the read’s own reasons', () => {
  const report = topReportOf(UNMEASURED);
  const cpuMemReason = report.cpuMemAbsent;
  if (cpuMemReason === null) throw new Error('the unmeasured fixture carries the shared reason');
  const diskReason = report.diskAbsent;
  if (diskReason === null) throw new Error('the unmeasured fixture carries the disk reason');
  const { container } = render(<BucketBars report={report} />);
  const rows = measuredRowElements();
  const node = report.nodes[0];
  if (node === undefined) throw new Error('the unmeasured fixture lists a node');
  // Capacity and allocatable are node facts, not measurements: they still sum and show; use
  // and free stay dashes. No track at all — an absence never reads as an empty zero.
  const sums = [sumOf([node.cpu]), sumOf([node.memory]), sumOf([node.disk])] as const;
  const formats = [formatCpu, formatBytes, formatBytes] as const;
  for (const [index, row] of rows.entries()) {
    const sum = sums[index];
    const format = formats[index];
    if (sum === undefined || format === undefined) throw new Error('three resource rows');
    expect(numbersOf(row)).toBe(numbersLine(sum, format));
    expect(sum.inUse).toBeNull();
    expect(fillWidthOf(row)).toBeNull();
    expect(row.querySelector('.resource-measured-track')).toBeNull();
  }
  expect(container.textContent).toContain(`CPU and memory: ${cpuMemReason}`);
  expect(container.textContent).toContain(`Disk: ${diskReason}`);
  // The request half still shows the read's reasons beside its rows.
  expect(screen.getAllByText(cpuMemReason).length).toBeGreaterThanOrEqual(2);
});

test('a partially measured read labels the limit instead of summing unknown nodes as zero', () => {
  const report = topReportOf(MIXED);
  if (report.nodes.length !== 2) throw new Error('the mixed fixture lists two nodes');
  const [first, second] = report.nodes;
  if (first === undefined || second === undefined) throw new Error('the mixed fixture lists nodes');
  render(<BucketBars report={report} />);
  expect(
    screen.getByText(
      `Measured use and free — shares of each resource's allocatable, summed over the read's 2 nodes`,
    ),
  ).toBeDefined();
  const rows = measuredRowElements();
  // CPU and memory are measured on one node only: no sum, no graphic, the wire's own count.
  const limit = 'not measured on 1 of 2 nodes';
  expect(screen.getByText(`CPU and memory: in use and free not summed — ${limit}`)).toBeDefined();
  for (const [key, line] of [
    ['cpu', first.cpu],
    ['memory', first.memory],
  ] as const) {
    const row = rows[key === 'cpu' ? 0 : 1];
    if (row === undefined) throw new Error(`the ${key} measured row renders`);
    const secondLine = key === 'cpu' ? second.cpu : second.memory;
    expect(numbersOf(row)).toBe(
      numbersLine(
        {
          capacity: line.capacity + secondLine.capacity,
          allocatable: line.allocatable + secondLine.allocatable,
          inUse: null,
          free: null,
        },
        key === 'cpu' ? formatCpu : formatBytes,
      ),
    );
    expect(row.querySelector('.resource-measured-track')).toBeNull();
    expect(fillWidthOf(row)).toBeNull();
  }
  // Disk was measured on both nodes, so its sums stand and its graphic draws.
  expect(screen.queryByText(/Disk: /)).toBeNull();
  const diskRow = rows[2];
  if (diskRow === undefined) throw new Error('the disk measured row renders');
  const diskUse = (first.disk.inUse ?? 0) + (second.disk.inUse ?? 0);
  const diskFree = (first.disk.free ?? 0) + (second.disk.free ?? 0);
  const diskAllocatable = first.disk.allocatable + second.disk.allocatable;
  expect(numbersOf(diskRow)).toBe(
    numbersLine(
      {
        capacity: first.disk.capacity + second.disk.capacity,
        allocatable: diskAllocatable,
        inUse: diskUse,
        free: diskFree,
      },
      formatBytes,
    ),
  );
  expect(fillWidthOf(diskRow)).toBe(sharePct(diskUse, diskAllocatable));
});

test('an overcommitted read fills the allocatable track but keeps the true numbers as written', () => {
  const report = overviewTopReport('top-cpu-overcommitted');
  const node = report.nodes[0];
  if (node === undefined) throw new Error('the overcommitted fixture lists a node');
  if (node.cpu.free === null || node.cpu.free >= 0) {
    throw new Error('the overcommitted fixture carries a negative cpu free');
  }
  render(<BucketBars report={report} />);
  const rows = measuredRowElements();
  const cpuRow = rows[0];
  if (cpuRow === undefined) throw new Error('the cpu measured row renders');
  // In use exceeds allocatable: the drawing clamps, the values never do.
  expect(fillWidthOf(cpuRow)).toBe(sharePct(node.cpu.inUse ?? 0, node.cpu.allocatable));
  expect(
    (cpuRow.querySelector<HTMLElement>('.resource-measured-fill')?.style.width ?? '').startsWith(
      '100',
    ),
  ).toBe(true);
  expect(numbersOf(cpuRow)).toBe(numbersLine(sumOf([node.cpu]), formatCpu));
  expect(numbersOf(cpuRow)).toContain(formatCpu(node.cpu.inUse));
  expect(numbersOf(cpuRow)).toContain(formatCpu(node.cpu.free));
  expect(numbersOf(cpuRow)).toContain('-');
});

test('a metrics join miss with no named reason leaves bare dashes and writes no wording of its own', () => {
  const report = matrixTopReport('top-metrics-name-mismatch');
  if (report.cpuMemAbsent !== null) throw new Error('the join miss names no cpu or memory reason');
  const { container } = render(<BucketBars report={report} />);
  const rows = measuredRowElements();
  for (const index of [0, 1]) {
    const row = rows[index];
    if (row === undefined) throw new Error('the cpu and memory measured rows render');
    // A bare dash: the read names no reason, so none is written and none is invented.
    expect(numbersOf(row)).toContain('in use — · free —');
    expect(row.querySelector('.resource-measured-track')).toBeNull();
  }
  expect(container.textContent).not.toContain('not measured');
  expect(container.textContent).not.toContain('not summed');
  // Disk was measured; its sums stand and its graphic draws.
  const node = report.nodes[0];
  if (node === undefined) throw new Error('the join-miss fixture lists a node');
  const diskRow = rows[2];
  if (diskRow === undefined) throw new Error('the disk measured row renders');
  expect(numbersOf(diskRow)).toBe(numbersLine(sumOf([node.disk]), formatBytes));
  expect(fillWidthOf(diskRow)).toBe(sharePct(node.disk.inUse ?? 0, node.disk.allocatable));
});

test('a zero-capacity read keeps its zeros, draws nothing, and never a dash or unknown', () => {
  const report = matrixTopReport('top-zero-capacity');
  const node = report.nodes[0];
  if (node === undefined) throw new Error('the zero-capacity fixture lists a node');
  render(<BucketBars report={report} />);
  const rows = measuredRowElements();
  const formats = [formatCpu, formatBytes, formatBytes] as const;
  for (const [index, row] of rows.entries()) {
    const format = formats[index];
    if (format === undefined) throw new Error('three resource rows');
    const line = [node.cpu, node.memory, node.disk][index];
    if (line === undefined) throw new Error('three wire lines');
    expect(numbersOf(row)).toBe(numbersLine(sumOf([line]), format));
    // A zero allocatable has no shares: no track, and the read's own zeros stay zeros.
    expect(row.querySelector('.resource-measured-track')).toBeNull();
    expect(fillWidthOf(row)).toBeNull();
  }
  expect(numbersOf(rows[2] as HTMLElement)).toBe(numbersLine(sumOf([node.disk]), formatBytes));
  // No dash and no unknown anywhere in the numbers: a zero-capacity read's own zeros stand.
  for (const row of rows) {
    expect(numbersOf(row).includes('—')).toBe(false);
    expect(numbersOf(row)).not.toContain('unknown');
    expect(numbersOf(row)).not.toContain('NaN');
  }
});

test('no render draws the old white usage tick on any fixture', () => {
  for (const report of [topReportOf(MEASURED), topReportOf(UNMEASURED), topReportOf(MIXED)]) {
    const { container } = render(<BucketBars report={report} />);
    expect(container.querySelector('[data-tick]')).toBeNull();
    container.remove();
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
    expect(container.textContent).toContain('Requested by bucket');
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
    // The measured graphic exists and paints its fill from a theme token in both themes.
    expect(
      flat.includes(
        '.resource-measured-fill { position: absolute; inset: 0 auto 0 0; background: var(--accent); }',
      ),
    ).toBe(true);
    // The ambiguous white usage tick is gone from the stylesheet too.
    expect(flat.includes('.resource-bar-tick')).toBe(false);
  });

  test.each(['dark', 'light'] as const)('the %s theme keeps every cue visible', async (theme) => {
    const tokens = await read('../styles/tokens.css');
    const props = effectiveProperties(tokens, theme);
    const platform = props.get('--seg-platform');
    const holes = props.get('--surface-2');
    const other = props.get('--fg-faint');
    const fill = props.get('--accent');
    expect(platform).toBeDefined();
    expect(holes).toBeDefined();
    expect(other).toBeDefined();
    expect(fill).toBeDefined();
    // Platform's dotted holes punch through its fill in this theme's own values.
    expect(platform).not.toBe(holes);
    // Platform's fill differs from Other's base, so stripe and dot never read as the same swatch.
    expect(platform).not.toBe(other);
    // The measured fill reads against the track it shares with the dotted holes.
    expect(fill).not.toBe(holes);
  });
});
