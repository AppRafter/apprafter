// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Shell's acceptance of a shown tab's Overview read as the tab's sourced facts (WI-971;
// correction 429ce3e5): a pure verdict over the FULL query state snapshot, the target the
// entry is keyed by, the session clock's instant, and the saved cadence. Retained answers
// never pass: after a failed refetch TanStack keeps the old success data while the state
// turns error, so the state — not the presence of data — decides. A reached read alone may
// speak, its header must name the target the entry is keyed by, the count must be a known
// number (null was not read, never 0), and the client's own receipt must be within the
// cadence: a read that paused (the window hidden, the switch off) ages past it and stops
// speaking, and the background pulse's words stand again. Freshness is the session receipt
// (dataUpdatedAt), never the report's carried wall time; that time is consumed only as the
// read's own receipt and must be a real finite instant.

import type { LiveRead } from '../ipc/generated/LiveRead';
import type { StatusReport } from '../ipc/generated/StatusReport';
import type { ForegroundStatusView } from './pulsePresentation';

/** The slice of TanStack's query state this verdict consumes — stable, fully consumed. */
export interface ShownStatusQueryState {
  readonly status: 'pending' | 'error' | 'success';
  readonly data: LiveRead<StatusReport> | undefined;
  /** The session's own receipt of this answer, epoch ms; never the report's carried time. */
  readonly dataUpdatedAt: number;
}

export interface ShownStatusAsk {
  /** The target the cache entry is keyed by; the report's header must name it. */
  readonly target: string;
  /** The session clock's instant (the display tick) the age is measured at. */
  readonly now: number;
  /** The saved cadence in ms: the oldest receipt that still counts as in accord. */
  readonly cadenceMs: number;
}

/**
 * The verdict: the shown tab's known count and verdict from its own Overview read, or null —
 * and null always means the pulse's own honest words stand, never a zero invented, never an
 * old success dressed as current.
 */
export function acceptShownOverviewStatus(
  state: ShownStatusQueryState | null,
  ask: ShownStatusAsk,
): ForegroundStatusView | null {
  // Retained error: a failed refetch leaves old data in the entry while its state says the
  // backend refused — the refusal is the answer, the old zero is not current.
  if (state === null || state.status !== 'success' || state.data === undefined) return null;
  const read = state.data;
  // Non-reached or report-less: nothing the read actually learned about this cluster.
  if (read.reach.status !== 'reached' || read.report === null) return null;
  // The read's own receipt must be a real instant; it is never the freshness basis.
  if (!Number.isFinite(read.at)) return null;
  // Wrong target/report: a retained entry whose header names another target never speaks.
  if (read.report.target.name !== ask.target) return null;
  const approvals = read.report.summary.approvals;
  // Unknown was not read — never promoted to a number; a non-finite count is no count.
  if (approvals === null || !Number.isFinite(approvals)) return null;
  // Stale: the session receipt aged to the saved cadence — paused or hidden, the read is due
  // for a refresh it is not getting, so it stops speaking (a small negative skew is a
  // just-received answer, not an age).
  const age = ask.now - state.dataUpdatedAt;
  if (!Number.isFinite(state.dataUpdatedAt) || age >= ask.cadenceMs) return null;
  return { approvals, health: read.report.summary.health };
}
