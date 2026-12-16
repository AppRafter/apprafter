// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Copy and typed outcome formatting helpers for D.10 Platform controls and modals.
import type { AlertCalloutTone } from '../../components/AlertCallout';
import type { AutoscaleMode } from '../../ipc/generated/AutoscaleMode';
import type { PlatformAutoscaleExecuted } from '../../ipc/generated/PlatformAutoscaleExecuted';
import type { PlatformEnvExecuted } from '../../ipc/generated/PlatformEnvExecuted';
import type { PlatformFreezeExecuted } from '../../ipc/generated/PlatformFreezeExecuted';
import type { PlatformRecheckExecuted } from '../../ipc/generated/PlatformRecheckExecuted';
import type { PlatformUnfreezeExecuted } from '../../ipc/generated/PlatformUnfreezeExecuted';
import type { PlatformUpgradeExecuted } from '../../ipc/generated/PlatformUpgradeExecuted';
import type { RecheckOutcome } from '../../ipc/generated/RecheckOutcome';
import type { RescueExecuted } from '../../ipc/generated/RescueExecuted';

export interface OutcomeMessage {
  readonly tone: AlertCalloutTone;
  readonly title: string;
  readonly detail: string;
}

export const AUTOSCALE_MODES: readonly {
  readonly value: AutoscaleMode;
  readonly label: string;
  readonly summary: string;
}[] = [
  {
    value: 'full',
    label: 'Full (vertical up & down + scale-down)',
    summary: 'Allows both scale-up and scale-down to track cluster utilization.',
  },
  {
    value: 'up-only',
    label: 'Up-only (scale-up, never shrink)',
    summary: 'Raises resource requests when needed without shrinking running pods.',
  },
  {
    value: 'off',
    label: 'Off (disable autoscaling)',
    summary: 'Disables autoscaling; components keep static requests until re-enabled.',
  },
];

function recheckNote(recheck: RecheckOutcome): string {
  switch (recheck) {
    case 'completed':
      return 'Upstream chart index rechecked before applying.';
    case 'skipped_cached':
      return 'Used cached chart index (--cached).';
    case 'timed_out':
      return 'Upstream recheck timed out; upgrade patch was still applied.';
    default: {
      const rest: never = recheck;
      return rest;
    }
  }
}

export function describeRecheckOutcome(executed: PlatformRecheckExecuted): OutcomeMessage {
  switch (executed.outcome) {
    case 'completed':
      return {
        tone: 'ok',
        title: 'Upstream check complete',
        detail:
          'PlatformController refreshed status.lastUpstreamCheck from the upstream chart index.',
      };
    case 'timed_out':
      return {
        tone: 'warn',
        title: 'Upstream check timed out',
        detail:
          'PlatformController did not update status.lastUpstreamCheck within the timeout window.',
      };
    case 'platform_stack_missing':
      return {
        tone: 'warn',
        title: 'PlatformStack default missing',
        detail: 'PlatformStack apprafter-system/default was not found on this cluster.',
      };
    case 'refused':
      return {
        tone: 'err',
        title: 'Upstream check refused',
        detail: `Kubernetes refused the recheck annotation patch (${executed.kind}).`,
      };
    case 'unknown':
      return {
        tone: 'warn',
        title: 'Upstream check outcome unknown',
        detail: 'The annotation write was dispatched without a definitive answer.',
      };
    default: {
      const rest: never = executed;
      return rest;
    }
  }
}

export function describeUpgradeOutcome(executed: PlatformUpgradeExecuted): OutcomeMessage {
  switch (executed.outcome) {
    case 'applied':
      return {
        tone: executed.recheck === 'timed_out' ? 'warn' : 'ok',
        title:
          executed.to === null
            ? 'Platform set to track channel latest'
            : `Platform pinned to ${executed.to}`,
        detail: recheckNote(executed.recheck),
      };
    case 'refused':
      return {
        tone: 'err',
        title: 'Upgrade patch refused',
        detail: `Kubernetes refused the PlatformStack update (${executed.kind}).`,
      };
    case 'unknown':
      return {
        tone: 'warn',
        title: 'Upgrade outcome unknown',
        detail: 'The PlatformStack patch was dispatched without a definitive answer.',
      };
    case 'wrong_target':
      return {
        tone: 'err',
        title: 'Target mismatch',
        detail: `Expected target ${executed.expected}, plan carried ${executed.carried}.`,
      };
    default: {
      const rest: never = executed;
      return rest;
    }
  }
}

export function describeFreezeOutcome(executed: PlatformFreezeExecuted): OutcomeMessage {
  switch (executed.outcome) {
    case 'applied':
      return {
        tone: 'ok',
        title: `Component ${executed.component} frozen at ${executed.version}`,
        detail: `Recorded spec.overrides.${executed.component}.pin on PlatformStack/default.`,
      };
    case 'refused':
      return {
        tone: 'err',
        title: 'Component freeze refused',
        detail: `Kubernetes refused the override patch (${executed.kind}).`,
      };
    case 'unknown':
      return {
        tone: 'warn',
        title: 'Component freeze outcome unknown',
        detail: 'The freeze patch was dispatched without a definitive answer.',
      };
    case 'wrong_target':
      return {
        tone: 'err',
        title: 'Target mismatch',
        detail: `Expected target ${executed.expected}, plan carried ${executed.carried}.`,
      };
    default: {
      const rest: never = executed;
      return rest;
    }
  }
}

export function describeUnfreezeOutcome(executed: PlatformUnfreezeExecuted): OutcomeMessage {
  switch (executed.outcome) {
    case 'applied':
      return {
        tone: 'ok',
        title: `Component ${executed.component} unfrozen`,
        detail: `Cleared spec.overrides.${executed.component}.pin; component follows the channel release again.`,
      };
    case 'refused':
      return {
        tone: 'err',
        title: 'Component unfreeze refused',
        detail: `Kubernetes refused clearing the override (${executed.kind}).`,
      };
    case 'unknown':
      return {
        tone: 'warn',
        title: 'Component unfreeze outcome unknown',
        detail: 'The unfreeze patch was dispatched without a definitive answer.',
      };
    case 'wrong_target':
      return {
        tone: 'err',
        title: 'Target mismatch',
        detail: `Expected target ${executed.expected}, plan carried ${executed.carried}.`,
      };
    default: {
      const rest: never = executed;
      return rest;
    }
  }
}

export function describeAutoscaleOutcome(executed: PlatformAutoscaleExecuted): OutcomeMessage {
  switch (executed.outcome) {
    case 'applied':
      return {
        tone: 'ok',
        title: `Autoscaling set to ${executed.mode}`,
        detail:
          executed.mode === 'off'
            ? 'Autoscale is now disabled; recreated pods without explicit resources revert to the 32Mi platform seed.'
            : `Updated spec.resources.autoscale.mode to ${executed.mode}.`,
      };
    case 'refused':
      return {
        tone: 'err',
        title: 'Autoscale update refused',
        detail: `Kubernetes refused the autoscale update (${executed.kind}).`,
      };
    case 'unknown':
      return {
        tone: 'warn',
        title: 'Autoscale update outcome unknown',
        detail: 'The autoscale patch was dispatched without a definitive answer.',
      };
    case 'wrong_target':
      return {
        tone: 'err',
        title: 'Target mismatch',
        detail: `Expected target ${executed.expected}, plan carried ${executed.carried}.`,
      };
    default: {
      const rest: never = executed;
      return rest;
    }
  }
}

export function describeEnvOutcome(executed: PlatformEnvExecuted): OutcomeMessage {
  switch (executed.outcome) {
    case 'applied':
      return {
        tone: 'ok',
        title: `Default environment set to ${executed.env}`,
        detail:
          'Updated spec.defaultEnvironment (soft preselect hint for `app add`; existing applications are unaffected).',
      };
    case 'refused':
      return {
        tone: 'err',
        title: 'Default environment update refused',
        detail: `Kubernetes refused the defaultEnvironment patch (${executed.kind}).`,
      };
    case 'unknown':
      return {
        tone: 'warn',
        title: 'Default environment outcome unknown',
        detail: 'The defaultEnvironment patch was dispatched without a definitive answer.',
      };
    case 'wrong_target':
      return {
        tone: 'err',
        title: 'Target mismatch',
        detail: `Expected target ${executed.expected}, plan carried ${executed.carried}.`,
      };
    default: {
      const rest: never = executed;
      return rest;
    }
  }
}

export function describeRescueOutcome(executed: RescueExecuted): OutcomeMessage {
  switch (executed.outcome) {
    case 'completed':
      return {
        tone: 'ok',
        title: 'Platform rescue complete',
        detail: `Re-bootstrapped Cilium, Argo CD, and PlatformStack ${executed.platformVersion} (tier ${executed.tier}; ${executed.stepsCompleted} stages).`,
      };
    case 'failed':
      return {
        tone: 'err',
        title: `Platform rescue failed at ${executed.step}`,
        detail: executed.detail,
      };
    case 'wrong_target':
      return {
        tone: 'err',
        title: 'Target mismatch',
        detail: `Expected target ${executed.expected}, plan carried ${executed.carried}.`,
      };
    default: {
      const rest: never = executed;
      return rest;
    }
  }
}
