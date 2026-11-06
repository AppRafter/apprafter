// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// What a screen says about one target's native pulse (WI-838): the dot's tone, the sentence a
// reader hears, and the metadata strings a tooltip may show. This projects the supplied
// TargetPulse and owns no data: it derives no health, no reach, no freshness — every verdict
// and every epoch passes through as Core and the notifier supplied it. No query, no timer, no
// subscription, no ambient clock: a missing pulse is projected too, so a screen never has to
// guess. Absent facts stay absent and distinct (GOTCHA-576): null is not 0, unknown health is
// not "never checked", checkedAt null is not a fabricated date.
import type { ClusterReach } from '../ipc/generated/ClusterReach';
import type { Health } from '../ipc/generated/Health';
import type { TargetPulse } from '../ipc/generated/TargetPulse';

/** The dot tone a pulse can ask for: Dot's own palette, minus the accent a pulse never earns. */
export type PulseTone = 'ok' | 'warn' | 'err' | 'unknown';

/** One target's pulse as a screen shows it: tone, sentence, count and metadata strings. */
export interface TargetPulseView {
  readonly tone: PulseTone;
  /** The dot's accessible label; says nothing a pulse did not supply. */
  readonly label: string;
  /** Pending approvals as supplied; null when the pulse cannot say — never a derived 0. */
  readonly approvals: number | null;
  /** Why the count is unknown, as the notifier supplied it; null when it names no reason. */
  readonly approvalsUnknownReason: string | null;
  /** The supplied check instant, formatted; distinct when the pulse carries none. */
  readonly checkedAtLabel: string;
  /** Tooltip metadata, values only as supplied; null stays unavailable, never a guess. */
  readonly reachLabel: string;
  readonly platformVersionLabel: string;
  readonly lastContactLabel: string;
  readonly nextCheckLabel: string;
}

/** Core's verdict, mapped tone by tone; nothing here re-computes it. */
const HEALTH_TONES: Record<Health, PulseTone> = {
  ok: 'ok',
  attention: 'warn',
  failing: 'err',
  unknown: 'unknown',
};

/** A measured health, annotated: it is what the last report said, not a live promise. */
const HEALTH_LABELS: Record<Exclude<Health, 'unknown'>, string> = {
  ok: 'Healthy (last reported)',
  attention: 'Needs attention (last reported)',
  failing: 'Failing (last reported)',
};

/**
 * The dot's sentence: the health verdict as supplied — "Health unavailable" when Core could not
 * say, never "never checked" — and, orthogonally, "Notifications off" when the notifier does not
 * read this target at all. Neither fact stands in for the other.
 */
function pulseLabel(pulse: TargetPulse): string {
  const health = pulse.health === 'unknown' ? 'Health unavailable' : HEALTH_LABELS[pulse.health];
  return pulse.enabled ? health : `Notifications off · ${health}`;
}

/** A supplied value as the tooltip may show it; null stays unavailable, word for word. */
function supplied(prefix: string, value: string | null): string {
  return value === null ? `${prefix} unavailable` : `${prefix} ${value}`;
}

/** A supplied instant, formatted clock-free: the epoch is said back, no age or cadence added. */
function instant(prefix: string, at: number | null): string {
  return supplied(prefix, at !== null && Number.isFinite(at) ? new Date(at).toISOString() : null);
}

/** The supplied reach status, as a value only; null is pre-first-read, never a verdict. */
function reachLabel(reach: ClusterReach | null): string {
  return supplied('Reach', reach === null ? null : reach.status);
}

/**
 * The projection: one pulse in, the view a screen shows out. `undefined` — the screen has no
 * pulse for this target yet — projects too, with the count null (not 0) and every time and
 * value unavailable, so silence from the notifier is never read as a healthy zero.
 */
export function projectTargetPulse(pulse: TargetPulse | undefined): TargetPulseView {
  if (pulse === undefined) {
    return {
      tone: 'unknown',
      label: 'Status unavailable',
      approvals: null,
      approvalsUnknownReason: null,
      checkedAtLabel: instant('Last check', null),
      reachLabel: reachLabel(null),
      platformVersionLabel: supplied('Version', null),
      lastContactLabel: instant('Last contact', null),
      nextCheckLabel: instant('Next check', null),
    };
  }
  return {
    tone: HEALTH_TONES[pulse.health],
    label: pulseLabel(pulse),
    approvals: pulse.approvals,
    approvalsUnknownReason: pulse.approvalsUnknownReason,
    checkedAtLabel: instant('Last check', pulse.checkedAt),
    reachLabel: reachLabel(pulse.reach),
    platformVersionLabel: supplied('Version', pulse.platformVersion),
    lastContactLabel: instant('Last contact', pulse.lastContact),
    nextCheckLabel: instant('Next check', pulse.nextCheck),
  };
}
