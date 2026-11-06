// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// One target in the store: its name, the CLI-default tag, provider and region, default tier and
// server type as stored, and its two actions — open it (or switch to its tab) and make it the
// CLI's default. Beside the name, the target's native pulse as the Shell passed it (WI-839):
// the health dot and the approvals badge of the shared projection, a visible notification-off
// tag when the notifier does not read this target, and the last check said once for a screen
// reader and a pointer. Every pulse fact is the projection's sentence, nothing derived here;
// without a pulse the card says the status is unavailable. The stored fields stay the local
// TargetSummary's alone.
import { useId } from 'react';
import { ApprovalsBadge } from '../../components/ApprovalsBadge';
import { Button } from '../../components/Button';
import { Dot } from '../../components/Dot';
import { Tag } from '../../components/Tag';
import type { TargetPulse } from '../../ipc/generated/TargetPulse';
import type { TargetSummary } from '../../ipc/generated/TargetSummary';
import { projectTargetPulse } from '../../state/pulsePresentation';
import { serverLine, tierLabel } from './labels';

export interface TargetCardProps {
  readonly target: TargetSummary;
  /** It has a tab: the button switches to it instead of opening another. */
  readonly open: boolean;
  /**
   * The notifier's pulse for this target, matched by its name (WI-839); absent while the
   * Shell's one query has no answer, or the notifier does not know the target at all.
   */
  readonly pulse?: TargetPulse | undefined;
  readonly onOpen: (name: string) => void;
  readonly onMakeDefault: (name: string) => void;
}

const tierLine = (target: TargetSummary) =>
  target.defaultTier === null && target.tierLevel === null
    ? 'Default tier not set'
    : tierLabel(target.defaultTier, target.tierLevel);

export function TargetCard({ target, open, pulse, onOpen, onMakeDefault }: TargetCardProps) {
  const nameId = useId();
  const { name } = target;
  const pulseView = projectTargetPulse(pulse);
  const pulseMeta = `${pulseView.label} · ${pulseView.checkedAtLabel}`;
  return (
    <article className="target-card" aria-labelledby={nameId}>
      <span className="target-card-head">
        <span className="target-card-name" id={nameId}>
          {name}
        </span>
        {target.isCliDefault && (
          <Tag variant="outline" mono>
            CLI default
          </Tag>
        )}
        <span className="target-card-pulse" title={pulseMeta}>
          <Dot tone={pulseView.tone} label={pulseView.label} />
          <ApprovalsBadge count={pulseView.approvals} reason={pulseView.approvalsUnknownReason} />
          <span className="sr-only">{pulseView.checkedAtLabel}</span>
        </span>
        {pulse !== undefined && !pulse.enabled && <Tag variant="outline">Notifications off</Tag>}
      </span>
      <span className="target-card-meta">{`${target.provider} · ${target.region ?? 'region not set'}`}</span>
      <span className="target-card-meta">{serverLine(target.serverType)}</span>
      <span className="target-card-tier">{tierLine(target)}</span>
      <span className="target-card-actions">
        <Button
          size={28}
          variant={open ? 'secondary' : 'primary'}
          aria-label={`${open ? 'Switch to' : 'Open'} ${name}`}
          onClick={() => onOpen(name)}
        >
          {open ? 'Switch to tab' : 'Open in new tab'}
        </Button>
        {!target.isCliDefault && (
          <Button
            size={28}
            variant="ghost"
            aria-label={`Make ${name} the CLI default`}
            onClick={() => onMakeDefault(name)}
          >
            Make default for the CLI
          </Button>
        )}
      </span>
    </article>
  );
}
