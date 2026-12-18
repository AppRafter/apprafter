// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The approvals count as a badge: a known zero is nothing at all, a known count is the shared
// Badge (99+ at most, the sentence said once), and an unknown count is a visible ? whose title
// gives the native reason. The count and its reason arrive as props; nothing is counted here.
import { Badge } from './Badge';

export interface ApprovalsBadgeProps {
  /** Pending approvals when the pulse knows; null when it cannot say. Never derived here. */
  count: number | null;
  /** Why the count is unknown, as the native pulse supplied it; null when it names no reason. */
  reason?: string | null;
}

/** A missing or refused count: a visible ?, no zero invented, the reason or the lack said. */
const UNKNOWN_COUNT = 'Approval count unavailable';

export function ApprovalsBadge({ count, reason = null }: ApprovalsBadgeProps) {
  if (count === null) {
    const said = reason ?? UNKNOWN_COUNT;
    return (
      <span className="badge" data-tone="warn" title={said}>
        <span aria-hidden="true">?</span>
        <span className="sr-only">{said}</span>
      </span>
    );
  }
  if (count <= 0) return null;
  return <Badge count={count} tone="warn" label="approvals waiting" />;
}
