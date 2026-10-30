// SPDX-License-Identifier: FSL-1.1-Apache-2.0

/**
 * A compact age for display only: how long ago an instant was, counted by the clock a
 * screen explicitly passes. This formats elapsed time and nothing else — it is never a
 * freshness, health, retention or scheduling verdict; the screens and the core decide that.
 *
 * There is no ambient clock here: no `Date.now`, no timers, no IO. A screen that has no
 * instant to show passes `null` and never calls this.
 */
export function relativeAge(at: number, now: number): string {
  if (!Number.isFinite(at) || !Number.isFinite(now)) return 'unknown';
  const elapsed = now - at;
  // Subsecond — and a future clock skew clamps here: a few seconds ahead never read as
  // a negative or as "0 s ago".
  if (elapsed < 1000) return 'just now';
  if (elapsed < 60_000) return `${Math.floor(elapsed / 1000)} s ago`;
  if (elapsed < 3_600_000) return `${Math.floor(elapsed / 60_000)} min ago`;
  if (elapsed < 86_400_000) return `${Math.floor(elapsed / 3_600_000)} h ago`;
  return `${Math.floor(elapsed / 86_400_000)} d ago`;
}
