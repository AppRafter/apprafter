// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Display-only calendar grouping for the Inbox page (WI-786): which local calendar day each
// entry was appended on — Today, Yesterday, or its date — and the entry's wall-clock time, all
// in the caller's own zone against the caller's own `nowMs`. Pure and immutable: no Date.now,
// no store, no hidden clock, and never a rewrite of an entry — the groups carry the very
// references that came in, in the order they came. This is presentation chrome for a list, NOT
// a Core horizon, a staleness verdict or a TTL; it knows nothing about any of those.
// Honesty: a finite instant outside ECMA-402's representable bounds (Number.isFinite is not
// representability — the formatter answers a RangeError past ±8.64e15), an unknown zone, and a
// clock the caller cannot represent each answer unavailable words — never a throw the page
// cannot render, never a guess, never a clamp to epoch zero, never a silent re-read as UTC.
import type { InboxItem } from '../ipc/generated/InboxItem';

/** The instant bounds ECMA-402 itself answers; a finite instant outside them is unavailable. */
const MAX_TIME_MS = 8.64e15;
const UNAVAILABLE_DAY = 'Date unavailable';
const UNAVAILABLE_TIME = 'Time unavailable';

/** One calendar-day run: a stable React key, the day's label, and that day's own entries. */
export interface InboxDayGroup {
  /** The day's own key plus the run number, so interleaved days stay distinct React keys. */
  readonly key: string;
  /** 'Today', 'Yesterday', the day's date ('20 Oct 2026'), or the honest unavailable words. */
  readonly label: string;
  /** The entries of this day: the caller's own references, input order preserved. */
  readonly items: readonly InboxItem[];
}

/** One instant's caller-zone calendar day: the Y, M and D the zone itself reports. */
interface DayParts {
  readonly year: string;
  readonly month: string;
  readonly day: string;
}

function dayFormatter(zone: string): Intl.DateTimeFormat | null {
  try {
    return new Intl.DateTimeFormat('en-CA', {
      year: 'numeric',
      month: '2-digit',
      day: '2-digit',
      timeZone: zone,
    });
  } catch {
    return null; // An unknown zone is never silently re-read as UTC.
  }
}

function partsOf(formatter: Intl.DateTimeFormat, time: number): DayParts | null {
  if (!Number.isFinite(time) || Math.abs(time) > MAX_TIME_MS) return null;
  try {
    const byType = new Map<string, string>();
    for (const part of formatter.formatToParts(time)) byType.set(part.type, part.value);
    const year = byType.get('year');
    const month = byType.get('month');
    const day = byType.get('day');
    return year !== undefined && month !== undefined && day !== undefined
      ? { year, month, day }
      : null;
  } catch {
    return null;
  }
}

function dayKeyOf(parts: DayParts): string {
  return `${parts.year}-${parts.month}-${parts.day}`;
}

function dateLabel(timeZone: string, time: number): string {
  try {
    return new Intl.DateTimeFormat('en-GB', {
      day: 'numeric',
      month: 'short',
      year: 'numeric',
      timeZone,
    }).format(time);
  } catch {
    return UNAVAILABLE_DAY;
  }
}

/** The entry's clock time ('11:45') in the asked zone; honest words when it cannot be said. */
export function formatInboxTime(at: number, timeZone: string): string {
  if (!Number.isFinite(at) || Math.abs(at) > MAX_TIME_MS) return UNAVAILABLE_TIME;
  try {
    return new Intl.DateTimeFormat('en-GB', {
      hour: '2-digit',
      minute: '2-digit',
      hourCycle: 'h23',
      timeZone,
    }).format(at);
  } catch {
    return UNAVAILABLE_TIME;
  }
}

/**
 * Group ready entries by the calendar day they were appended on, in the caller's zone, against
 * the caller's explicit clock. Consecutive runs of one day become one group; the groups keep
 * the input's order and every entry keeps its input place, so nothing is ever re-sorted or
 * re-filtered here — narrowing the list is the page's own UI act, not this helper's.
 *
 * Yesterday is the local calendar day before today's — calendar arithmetic, never a duration.
 * The first instant carrying today's caller-zone Y/M/D is found by search over the instant
 * axis, where the local date is monotonic; one millisecond before it is the previous local
 * day's last instant, and its date is yesterday. Searching is what keeps the answer right on
 * the day the zone's offset steps: on a fall-back day the morning runs at the earlier offset,
 * so `now` minus its own wall-clock time-of-day lands before the true midnight and a
 * duration-based prior day mislabels the rest of that day.
 */
export function groupInboxByDay(
  items: readonly InboxItem[],
  nowMs: number,
  timeZone: string,
): readonly InboxDayGroup[] {
  const formatter = dayFormatter(timeZone);
  const now = formatter === null ? null : partsOf(formatter, nowMs);
  const nowKey = now === null ? null : dayKeyOf(now);
  let yesterdayKey: string | null = null;
  if (formatter !== null && now !== null) {
    const today = dayKeyOf(now);
    // Lower bound: an instant that cannot be on today's calendar day, stepped back until sure.
    let low = nowMs - 48 * 3600000;
    for (let guard = 0; guard < 5; guard += 1) {
      const parts = partsOf(formatter, low);
      if (parts === null || dayKeyOf(parts) !== today) break;
      low -= 24 * 3600000;
    }
    // The first instant whose local date is today's: binary search the monotone boundary.
    let high = nowMs;
    while (high - low > 1) {
      const mid = low + Math.floor((high - low) / 2);
      const parts = partsOf(formatter, mid);
      if (parts !== null && dayKeyOf(parts) === today) high = mid;
      else low = mid;
    }
    const before = partsOf(formatter, high - 1);
    if (before !== null) yesterdayKey = dayKeyOf(before);
  }

  const groups: InboxDayGroup[] = [];
  let accKey: string | null | undefined; // undefined until the first entry makes a key
  let accLabel = UNAVAILABLE_DAY;
  let acc: InboxItem[] = [];
  const flush = () => {
    if (acc.length === 0) return;
    groups.push({
      key: `${accKey ?? 'unavailable'}#${groups.length}`,
      label: accLabel,
      items: acc,
    });
    acc = [];
  };
  for (const item of items) {
    const parts = formatter === null ? null : partsOf(formatter, item.at);
    const key = parts === null ? null : dayKeyOf(parts);
    if (key !== accKey) {
      flush();
      accKey = key;
      accLabel =
        key === null
          ? UNAVAILABLE_DAY
          : key === nowKey
            ? 'Today'
            : key === yesterdayKey
              ? 'Yesterday'
              : dateLabel(timeZone, item.at);
    }
    acc.push(item);
  }
  flush();
  return groups;
}
