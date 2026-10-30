// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The cluster's resource packet: three resource rows sharing one four-bucket legend. Each row
// draws the wire buckets' own request facts as shares of the row's drawing scale — the larger
// of that resource's total requested and total measured use — and marks the measured in-use
// position with a tick only where the read measured one. The scale is drawing geometry, not a
// capacity fact: the visible numbers are the core totals themselves, and nothing here sums
// buckets, claims a capacity share or derives a verdict.
import type { Bucket } from '../ipc/generated/Bucket';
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
}

/** Drawing geometry only: a share of the row's scale, clamped for the track, never for a value. */
const share = (value: number, scale: number): number =>
  scale > 0 ? Math.min(100, (value / scale) * 100) : 0;

export function BucketBars({ report }: BucketBarsProps) {
  const rows: ResourceRow[] = [
    {
      key: 'cpu',
      name: 'CPU',
      request: (totals) => totals.cpuRequest,
      use: (totals) => totals.cpuUse,
      format: formatCpu,
      reason: report.cpuMemAbsent,
    },
    {
      key: 'memory',
      name: 'Memory',
      request: (totals) => totals.memRequest,
      use: (totals) => totals.memUse,
      format: formatBytes,
      reason: report.cpuMemAbsent,
    },
    {
      key: 'disk',
      name: 'Disk',
      request: (totals) => totals.diskRequest,
      use: (totals) => totals.diskUse,
      format: formatBytes,
      reason: report.diskAbsent,
    },
  ];
  return (
    <div className="resource-bars">
      <p className="resource-bars-note">Request shares, not capacity</p>
      <ul className="resource-bars-legend">
        {BUCKETS.map((bucket) => (
          <li key={bucket} className="resource-legend-key" data-bucket={bucket}>
            {BUCKET_LABEL[bucket]}
          </li>
        ))}
      </ul>
      {rows.map((row) => {
        const requested = row.request(report.total);
        const use = row.use(report.total);
        const scale = Math.max(requested, use ?? 0);
        return (
          <div key={row.key} className="resource-bar-row" data-resource={row.key}>
            <div className="resource-bar-head">
              <span className="resource-bar-name">{row.name}</span>
              <span className="resource-bar-numbers">
                {`requested ${row.format(requested)} · in use ${row.format(use)}`}
              </span>
            </div>
            <div className="resource-bar-track" aria-hidden="true">
              {report.buckets.map((entry) => (
                <span
                  key={entry.bucket}
                  className="resource-bar-seg"
                  data-bucket={entry.bucket}
                  style={{ width: `${share(row.request(entry.totals), scale)}%` }}
                />
              ))}
              {use !== null && row.reason === null && (
                <span
                  className="resource-bar-tick"
                  data-tick=""
                  style={{ left: `${share(use, scale)}%` }}
                />
              )}
            </div>
            <ul className="sr-only">
              {report.buckets.map((entry) => (
                <li key={entry.bucket}>
                  {`${BUCKET_LABEL[entry.bucket]} requests ${row.format(row.request(entry.totals))}`}
                </li>
              ))}
            </ul>
            {row.reason !== null && <p className="resource-bar-reason">{row.reason}</p>}
          </div>
        );
      })}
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
