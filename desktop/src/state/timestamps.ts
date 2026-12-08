// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Formats ISO/RFC-3339 timestamps into concise local-timezone display strings with
// full local + UTC ISO tooltips and deterministic epoch sorting values.

export interface FormattedTimestamp {
  /** Concise human-readable local date & time, e.g. "Oct 1, 2026, 15:00". */
  readonly display: string;
  /** Full local date & time with timezone name/offset plus original UTC ISO string. */
  readonly title: string;
  /** Parsed epoch milliseconds for deterministic sorting, or null if unparseable. */
  readonly epochMs: number | null;
}

export function formatLocalTimestamp(
  raw: string | null | undefined,
  options?: {
    readonly locale?: string | undefined;
    readonly timeZone?: string | undefined;
  },
): FormattedTimestamp | null {
  if (raw === null || raw === undefined) return null;
  const trimmed = raw.trim();
  if (trimmed.length === 0) return null;

  const epochMs = Date.parse(trimmed);
  if (!Number.isFinite(epochMs)) {
    return { display: trimmed, title: trimmed, epochMs: null };
  }

  const date = new Date(epochMs);
  const displayOpts: Intl.DateTimeFormatOptions = {
    year: 'numeric',
    month: 'short',
    day: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
    hour12: false,
    ...(options?.timeZone !== undefined ? { timeZone: options.timeZone } : {}),
  };
  const detailOpts: Intl.DateTimeFormatOptions = {
    year: 'numeric',
    month: 'short',
    day: 'numeric',
    hour: '2-digit',
    minute: '2-digit',
    second: '2-digit',
    hour12: false,
    timeZoneName: 'short',
    ...(options?.timeZone !== undefined ? { timeZone: options.timeZone } : {}),
  };

  const display = new Intl.DateTimeFormat(options?.locale, displayOpts).format(date);
  const localDetailed = new Intl.DateTimeFormat(options?.locale, detailOpts).format(date);
  const title = localDetailed === trimmed ? localDetailed : `${localDetailed} (UTC: ${trimmed})`;

  return { display, title, epochMs };
}
