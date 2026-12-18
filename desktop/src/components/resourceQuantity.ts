// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Display-only unit formatting for the resource packet: milli-cores in cores and an adaptive
// IEC byte count. Nothing here computes a cluster fact — no free, schedulable, totals, health
// or classification arithmetic; callers pass the wire number through unchanged. A null fact is
// an em dash, nonfinite input is 'unknown', a real zero is '0', and a negative fact keeps its
// sign in every unit.

const CORES = new Intl.NumberFormat('en-US', { maximumFractionDigits: 3 });

/** Milli-cores in cores, en-US, at most three decimals: `413` is `0.413 cores`. */
export function formatCpu(milli: number | null): string {
  if (milli === null) return '—';
  if (!Number.isFinite(milli)) return 'unknown';
  if (milli === 0) return '0 cores';
  return `${CORES.format(milli / 1000)} cores`;
}

const BYTE_UNITS = ['B', 'KiB', 'MiB', 'GiB', 'TiB', 'PiB', 'EiB'] as const;
const BYTES = new Intl.NumberFormat('en-US', { maximumFractionDigits: 2 });

/** Bytes in the largest IEC unit that still shows the value, en-US, at most two decimals:
 *  `11567756288` is `10.77 GiB`. A small known count stays in a unit where it is visible —
 *  `512` is `512 B`, never a rounded `0 KiB`. */
export function formatBytes(bytes: number | null): string {
  if (bytes === null) return '—';
  if (!Number.isFinite(bytes)) return 'unknown';
  if (bytes === 0) return '0 B';
  let unit = 0;
  let value = bytes;
  while (unit < BYTE_UNITS.length - 1 && Math.abs(value) >= 1024) {
    value /= 1024;
    unit += 1;
  }
  return `${BYTES.format(value)} ${BYTE_UNITS[unit] ?? BYTE_UNITS[0]}`;
}
