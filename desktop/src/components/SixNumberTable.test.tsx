// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The six-number table is proven against the generated Core fixture pack only: the named top
// fixture narrows through its own LiveRead/TopRead guards, the node comes from the report's
// list by guarded index, and no TypeScript-side report, Line or envelope is ever constructed.
// Cell expectations are the wire field itself through the unit formatter — a direct read, no
// subtraction oracle.
import { expect, test } from 'bun:test';
import { render, screen, within } from '@testing-library/react';
import type { NodeReport } from '../ipc/generated/NodeReport';
import type { TopReport } from '../ipc/generated/TopReport';
import { type TopFixtureId, topFixture } from '../ipc/mock/d5-fixtures';
import { formatBytes, formatCpu } from './resourceQuantity';
import { SixNumberTable } from './SixNumberTable';

const MEASURED: TopFixtureId = 'top-measured-with-other';
const UNMEASURED: TopFixtureId = 'top-unmeasured-with-other';

function topReportOf(id: TopFixtureId): TopReport {
  const read = topFixture(id);
  if (read.report === null) throw new Error(`${id} answers a report`);
  if (read.report.status !== 'report') throw new Error(`${id} is a report`);
  return read.report.report;
}

function nodeOf(id: TopFixtureId): NodeReport {
  const node = topReportOf(id).nodes[0];
  if (node === undefined) throw new Error(`${id} names a node`);
  return node;
}

test('the table is named after the node and carries seven columns and three resource rows', () => {
  const node = nodeOf(MEASURED);
  render(<SixNumberTable node={node} cpuMemAbsent={null} diskAbsent={null} />);
  const table = screen.getByRole('table', { name: 'solo-1' });
  const headers = within(table).getAllByRole('columnheader');
  expect(headers.map((header) => header.textContent)).toEqual([
    'Resource',
    'Capacity',
    'Allocatable',
    'Requested',
    'Schedulable',
    'In use',
    'Free',
  ]);
  expect(within(table).getAllByRole('row')).toHaveLength(4);
  expect(
    within(table)
      .getAllByRole('rowheader')
      .map((header) => header.textContent),
  ).toEqual(['CPU', 'Memory', 'Disk']);
});

test('all eighteen value cells read their own wire field through the unit formatter', () => {
  const node = nodeOf(MEASURED);
  render(<SixNumberTable node={node} cpuMemAbsent={null} diskAbsent={null} />);
  const table = screen.getByRole('table', { name: 'solo-1' });
  const cases = [
    { name: 'CPU', line: node.cpu, format: formatCpu },
    { name: 'Memory', line: node.memory, format: formatBytes },
    { name: 'Disk', line: node.disk, format: formatBytes },
  ] as const;
  for (const resource of cases) {
    const row = within(table).getByRole('rowheader', { name: resource.name }).closest('tr');
    if (row === null) throw new Error(`${resource.name} has its row`);
    const cells = within(row).getAllByRole('cell');
    expect(cells.map((cell) => cell.textContent)).toEqual([
      resource.format(resource.line.capacity),
      resource.format(resource.line.allocatable),
      resource.format(resource.line.requested),
      resource.format(resource.line.schedulable),
      resource.format(resource.line.inUse),
      resource.format(resource.line.free),
    ]);
  }
  // The named cpu facts themselves, straight off the wire line.
  const cpuRow = within(table).getByRole('rowheader', { name: 'CPU' }).closest('tr');
  if (cpuRow === null) throw new Error('the cpu row renders');
  const cpuCells = within(cpuRow).getAllByRole('cell');
  expect(cpuCells.map((cell) => cell.textContent)).toEqual([
    '2 cores',
    '1.9 cores',
    '0.425 cores',
    '1.475 cores',
    '0.413 cores',
    '1.487 cores',
  ]);
});

test('schedulable and free stay the two separate numbers the core precomputed', () => {
  const node = nodeOf(MEASURED);
  render(<SixNumberTable node={node} cpuMemAbsent={null} diskAbsent={null} />);
  const table = screen.getByRole('table', { name: 'solo-1' });
  const row = within(table).getByRole('rowheader', { name: 'CPU' }).closest('tr');
  if (row === null) throw new Error('the cpu row renders');
  const cells = within(row).getAllByRole('cell');
  expect(cells[3]?.textContent).toBe(formatCpu(node.cpu.schedulable));
  expect(cells[5]?.textContent).toBe(formatCpu(node.cpu.free));
  expect(node.cpu.schedulable).not.toBe(node.cpu.free);
});

test('an unmeasured read shows six em-dash cells with the source absence reasons', () => {
  const report = topReportOf(UNMEASURED);
  const node = report.nodes[0];
  if (node === undefined) throw new Error('the unmeasured fixture names a node');
  render(
    <SixNumberTable
      node={node}
      cpuMemAbsent={report.cpuMemAbsent}
      diskAbsent={report.diskAbsent}
    />,
  );
  expect(screen.getAllByText('—')).toHaveLength(6);
  const cpuMemReason = report.cpuMemAbsent;
  if (cpuMemReason === null) throw new Error('the unmeasured fixture carries the shared reason');
  const diskReason = report.diskAbsent;
  if (diskReason === null) throw new Error('the unmeasured fixture carries the disk reason');
  expect(screen.getAllByText(cpuMemReason)).toHaveLength(4);
  expect(screen.getAllByText(diskReason)).toHaveLength(2);
  const cpuMemNote = screen.getByText(`CPU and memory: ${cpuMemReason}`);
  expect(cpuMemNote.className).not.toBe('sr-only');
  expect(cpuMemNote.getAttribute('aria-hidden')).toBeNull();
  const diskNote = screen.getByText(`Disk: ${diskReason}`);
  expect(diskNote.className).not.toBe('sr-only');
  expect(diskNote.getAttribute('aria-hidden')).toBeNull();
  expect(cpuMemNote.closest('.data-table-scroll')).toBeNull();
  expect(diskNote.closest('.data-table-scroll')).toBeNull();
});

test('a known zero disk request renders as 0 B, not an absence dash', () => {
  const report = topReportOf(UNMEASURED);
  const node = report.nodes[0];
  if (node === undefined) throw new Error('the unmeasured fixture names a node');
  render(
    <SixNumberTable
      node={node}
      cpuMemAbsent={report.cpuMemAbsent}
      diskAbsent={report.diskAbsent}
    />,
  );
  const table = screen.getByRole('table', { name: 'solo-1' });
  const diskRow = within(table).getByRole('rowheader', { name: 'Disk' }).closest('tr');
  if (diskRow === null) throw new Error('the disk row renders');
  expect(within(diskRow).getAllByText('0 B')).toHaveLength(1);
  expect(within(diskRow).getAllByText('—')).toHaveLength(2);
});

test('rendering leaves the source node exactly as the pack handed it over', () => {
  const node = nodeOf(MEASURED);
  const before = structuredClone(node);
  render(<SixNumberTable node={node} cpuMemAbsent={null} diskAbsent={null} />);
  expect(screen.getByRole('table', { name: 'solo-1' })).toBeTruthy();
  expect(node).toEqual(before);
});
