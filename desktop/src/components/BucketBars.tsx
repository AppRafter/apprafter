// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The cluster's resource packet, split into its two honest halves, measured first. Measured:
// one row per resource whose graphic draws the summed in-use fact against the summed
// ALLOCATABLE — Core's own free is allocatable minus in use, so allocatable, not capacity, is
// the denominator — with capacity, allocatable, in use and free each labelled in text with
// units beside it. The graphic draws only where the sum is safe: every listed node measured
// and a nonzero allocatable; a partial read draws nothing and says why (the read's own reason,
// or the wire's own unmeasured count), never a zero for an absence and never a partial sum.
// Zero allocatable draws nothing and keeps the read's own zeros. Requested: the wire buckets'
// own request facts as shares of the total requested — a stable denominator, separate from the
// measured graphic — with every bucket named and numbered in a visible breakdown, so no color
// is the only cue. Clamping is drawing geometry, never a value; the visible numbers are the
// wire facts themselves, and nothing here sums buckets or derives a verdict.
import type { Bucket } from '../ipc/generated/Bucket';
import type { Line } from '../ipc/generated/Line';
import type { NodeReport } from '../ipc/generated/NodeReport';
import type { TopReport } from '../ipc/generated/TopReport';
import type { Totals } from '../ipc/generated/Totals';
import { formatBytes, formatCpu } from './resourceQuantity';

export interface BucketBarsProps {
  readonly report: TopReport;
}

const BUCKETS: readonly Bucket[] = ['platform', 'integrated', 'applications', 'other'];

const BUCKET_LABEL: Record<Bucket, string> = {
  platform: 'Platform',
  integrated: 'Integrated',
  applications: 'Applications',
  other: 'Other',
};

interface ResourceRow {
  readonly key: 'cpu' | 'memory' | 'disk';
  readonly name: 'CPU' | 'Memory' | 'Disk';
  readonly request: (totals: Totals) => number;
  readonly use: (totals: Totals) => number | null;
  readonly format: (value: number | null) => string;
  readonly reason: string | null;
  readonly line: (node: NodeReport) => Line;
}

/** Drawing geometry only: a share of the row's scale, clamped into the track, never a value. */
const share = (value: number, scale: number): number =>
  scale > 0 ? Math.min(100, (value / scale) * 100) : 0;

/** The measured graphic's geometry: in use as a share of allocatable, clamped into the track
 *  (an overcommitted read fills it; the text keeps the true numbers), never negative. */
const measuredShare = (inUse: number | null, allocatable: number): number =>
  inUse === null || allocatable <= 0 ? 0 : Math.min(100, Math.max(0, (inUse / allocatable) * 100));

/** What the read's own node list answers for one resource: capacity and allocatable always
 *  sum, use and free sum only when every listed node was measured — a partial sum
 *  under-counts, so it stays unknown. `measured` counts the nodes behind a sum; a gap between
 *  it and `nodes` is the only limit phrase this component ever writes, and it is the wire's
 *  own count. */
interface NodeSum {
  readonly capacity: number;
  readonly allocatable: number;
  readonly inUse: number | null;
  readonly free: number | null;
  readonly measured: number;
  readonly nodes: number;
}

function nodeSum(lines: readonly Line[]): NodeSum {
  let capacity = 0;
  let allocatable = 0;
  let inUse = 0;
  let free = 0;
  let measured = 0;
  for (const line of lines) {
    capacity += line.capacity;
    allocatable += line.allocatable;
    if (line.inUse !== null && line.free !== null) {
      measured += 1;
      inUse += line.inUse;
      free += line.free;
    }
  }
  const complete = lines.length > 0 && measured === lines.length;
  return {
    capacity,
    allocatable,
    inUse: complete ? inUse : null,
    free: complete ? free : null,
    measured,
    nodes: lines.length,
  };
}

/** The one limit phrase a partially measured resource may carry: the wire's own count of
 *  unmeasured nodes, with no invented reason. */
const partialLabel = (sum: NodeSum): string =>
  `not measured on ${sum.nodes - sum.measured} of ${sum.nodes} nodes`;

/** The visible footnote for one measured group: the read's own reason when it names one, else
 *  the partial count when a sum was withheld. An all-unmeasured group the read names no reason
 *  for stays bare — the dashes alone, never a wording the read did not carry. */
function footnoteFor(
  label: string,
  reason: string | null,
  sums: readonly NodeSum[],
): string | null {
  if (reason !== null) return `${label}: ${reason}`;
  const partial = sums.find((sum) => sum.measured > 0 && sum.measured < sum.nodes);
  return partial === undefined
    ? null
    : `${label}: in use and free not summed — ${partialLabel(partial)}`;
}

export function BucketBars({ report }: BucketBarsProps) {
  const rows: ResourceRow[] = [
    {
      key: 'cpu',
      name: 'CPU',
      request: (totals) => totals.cpuRequest,
      use: (totals) => totals.cpuUse,
      format: formatCpu,
      reason: report.cpuMemAbsent,
      line: (node) => node.cpu,
    },
    {
      key: 'memory',
      name: 'Memory',
      request: (totals) => totals.memRequest,
      use: (totals) => totals.memUse,
      format: formatBytes,
      reason: report.cpuMemAbsent,
      line: (node) => node.memory,
    },
    {
      key: 'disk',
      name: 'Disk',
      request: (totals) => totals.diskRequest,
      use: (totals) => totals.diskUse,
      format: formatBytes,
      reason: report.diskAbsent,
      line: (node) => node.disk,
    },
  ];
  const nodeCount = report.nodes.length;
  const sums = rows.map((row) => nodeSum(report.nodes.map(row.line)));
  const cpuMemNote = footnoteFor('CPU and memory', report.cpuMemAbsent, sums.slice(0, 2));
  const diskNote = footnoteFor('Disk', report.diskAbsent, sums.slice(2));
  return (
    <div className="resource-bars">
      <ul className="resource-bars-legend" aria-label="Resource buckets and usage marker">
        {BUCKETS.map((bucket) => (
          <li key={bucket} className="resource-legend-key" data-bucket={bucket}>
            {BUCKET_LABEL[bucket]}
          </li>
        ))}
        <li className="resource-legend-tick" data-tick="in-use">
          In use
        </li>
      </ul>
      {rows.map((row, index) => {
        const sum = sums[index];
        if (sum === undefined) throw new Error('three resource sums');
        const requested = row.request(report.total);
        // Scale segments and the in-use tick against cluster allocatable (or requested on
        // overcommit) so requests and measured consumption share one consistent horizontal scale.
        const denom = Math.max(sum.allocatable, requested);
        // Draw the in-use tick (and disk fill) only when every listed node was measured and
        // allocatable is positive: an absence never reads as zero, and zero capacity has no scale.
        const drawTick = sum.inUse !== null && sum.allocatable > 0;
        const diskFillOnly = row.key === 'disk' && requested === 0 && drawTick;
        const activeEntries = report.buckets.filter((entry) => row.request(entry.totals) > 0);
        const rowTitle = `capacity ${row.format(sum.capacity)} · allocatable ${row.format(
          sum.allocatable,
        )} · requested ${row.format(requested)} · used by pods ${row.format(
          row.use(report.total),
        )} · in use ${sum.inUse === null ? '—' : row.format(sum.inUse)} · free ${
          sum.free === null ? '—' : row.format(sum.free)
        }`;
        return (
          <div key={row.key} className="resource-bar-row" data-resource={row.key} title={rowTitle}>
            <div className="resource-bar-head">
              <span className="resource-bar-left">
                <span className="resource-bar-name">{row.name}</span>
                <span className="resource-bar-usage">
                  {sum.inUse === null
                    ? `— / ${row.format(sum.allocatable)} in use`
                    : `${row.format(sum.inUse)} / ${row.format(sum.allocatable)} in use`}
                </span>
              </span>
              <span className="resource-bar-numbers">
                {`${row.format(requested)} requested · ${
                  sum.free === null ? '—' : row.format(sum.free)
                } free`}
              </span>
            </div>
            <div className="resource-bar-track" aria-hidden="true">
              {diskFillOnly ? (
                <span
                  className="resource-bar-disk-fill"
                  style={{ width: `${measuredShare(sum.inUse, denom)}%` }}
                />
              ) : (
                <div className="resource-bar-segs">
                  {report.buckets.map((entry) => {
                    const value = row.request(entry.totals);
                    if (value <= 0) return null;
                    return (
                      <span
                        key={entry.bucket}
                        className="resource-bar-seg"
                        data-bucket={entry.bucket}
                        style={{ width: `${share(value, denom)}%` }}
                      />
                    );
                  })}
                </div>
              )}
              {drawTick && (
                <span
                  className="resource-bar-tick"
                  data-tick="in-use"
                  style={{ left: `${measuredShare(sum.inUse, denom)}%` }}
                />
              )}
            </div>
            {activeEntries.length > 0 && (
              <ul className="resource-bar-breakdown" aria-label={`${row.name} requests by bucket`}>
                {activeEntries.map((entry) => (
                  <li key={entry.bucket} data-bucket={entry.bucket}>
                    {`${BUCKET_LABEL[entry.bucket]} ${row.format(row.request(entry.totals))}`}
                  </li>
                ))}
              </ul>
            )}
          </div>
        );
      })}
      {nodeCount === 0 && <p className="resource-bar-reason">No nodes listed in read</p>}
      {cpuMemNote !== null && <p className="resource-bar-reason">{cpuMemNote}</p>}
      {diskNote !== null && <p className="resource-bar-reason">{diskNote}</p>}
      <div className="resource-bars-facts">
        {report.unscheduled > 0 && <span>{`Unscheduled pods: ${report.unscheduled}`}</span>}
        {report.unsampledUsage > 0 && <span>{`Unsampled usage: ${report.unsampledUsage}`}</span>}
        {report.unsampledDisk > 0 && <span>{`Unsampled disk: ${report.unsampledDisk}`}</span>}
        {report.otherNamespaces.length > 0 && (
          <span>{`Other namespaces: ${report.otherNamespaces.join(', ')}`}</span>
        )}
      </div>
    </div>
  );
}
