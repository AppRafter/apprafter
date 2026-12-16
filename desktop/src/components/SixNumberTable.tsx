// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// One node's three resource lines as a static six-number table: capacity, allocatable,
// requested, schedulable, in use and free — each read straight off the wire `Line`. The core
// precomputed schedulable and free, so nothing here subtracts or rebuilds a fact. An unmeasured
// use or free is an em dash plus the read's own absence reason — in the cell for a screen
// reader and as a visible footnote under the table — never a zero or an invented error.
import type { NodeReport } from '../ipc/generated/NodeReport';
import { formatBytes, formatCpu } from './resourceQuantity';

export interface SixNumberTableProps {
  readonly node: NodeReport;
  /** The shared cpu/memory absence reason of the same top read; null when measured. */
  readonly cpuMemAbsent: string | null;
  /** The disk read's own absence reason; null when measured. */
  readonly diskAbsent: string | null;
}

interface ResourceRow {
  readonly name: 'CPU' | 'Memory' | 'Disk';
  readonly line: NodeReport['cpu'];
  readonly cpuUnits: boolean;
  readonly reason: string | null;
}

const NOT_MEASURED = 'not measured';

function cell(
  value: number | null,
  format: (value: number | null) => string,
  reason: string | null,
) {
  if (value === null) {
    return (
      <>
        <span aria-hidden="true">—</span>
        <span className="sr-only">{reason ?? NOT_MEASURED}</span>
      </>
    );
  }
  return format(value);
}

export function SixNumberTable({ node, cpuMemAbsent, diskAbsent }: SixNumberTableProps) {
  const rows: ResourceRow[] = [
    { name: 'CPU', line: node.cpu, cpuUnits: true, reason: cpuMemAbsent },
    { name: 'Memory', line: node.memory, cpuUnits: false, reason: cpuMemAbsent },
    { name: 'Disk', line: node.disk, cpuUnits: false, reason: diskAbsent },
  ];
  const label = node.name.trim() === '' ? 'Resource facts' : node.name;
  // A footnote appears only where a wire use/free fact is absent — a presentation condition on
  // the read, not a Core computation. The reason is the source's own, or the plain fallback.
  const cpuMemUnmeasured =
    node.cpu.inUse === null ||
    node.cpu.free === null ||
    node.memory.inUse === null ||
    node.memory.free === null;
  const diskUnmeasured = node.disk.inUse === null || node.disk.free === null;
  return (
    <div className="resource-facts">
      <div className="data-table-scroll">
        <table className="data-table resource-facts-table" aria-label={label}>
          <thead>
            <tr>
              <th scope="col">Resource</th>
              <th scope="col">Capacity</th>
              <th scope="col">Allocatable</th>
              <th scope="col">Requested</th>
              <th scope="col">Schedulable</th>
              <th scope="col">In use</th>
              <th scope="col">Free</th>
            </tr>
          </thead>
          <tbody>
            {rows.map((row) => {
              const format = row.cpuUnits ? formatCpu : formatBytes;
              return (
                <tr key={row.name}>
                  <th scope="row">{row.name}</th>
                  <td>{cell(row.line.capacity, format, row.reason)}</td>
                  <td>{cell(row.line.allocatable, format, row.reason)}</td>
                  <td>{cell(row.line.requested, format, row.reason)}</td>
                  <td>{cell(row.line.schedulable, format, row.reason)}</td>
                  <td>{cell(row.line.inUse, format, row.reason)}</td>
                  <td>{cell(row.line.free, format, row.reason)}</td>
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>
      {cpuMemUnmeasured && (
        <p className="resource-bar-reason">{`CPU and memory: ${cpuMemAbsent ?? NOT_MEASURED}`}</p>
      )}
      {diskUnmeasured && (
        <p className="resource-bar-reason">{`Disk: ${diskAbsent ?? NOT_MEASURED}`}</p>
      )}
    </div>
  );
}
