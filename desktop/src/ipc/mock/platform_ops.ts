// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Stateful in-memory mock handlers for D.10 Platform control-plane commands:
// `platform upgrade`, `platform freeze`, `platform unfreeze`, `platform rescue`,
// `platform autoscale set`, `platform env set`, plus upstream recheck.
import type { AutoscaleMode } from '../generated/AutoscaleMode';
import type { LiveRead } from '../generated/LiveRead';
import type { PlanView } from '../generated/PlanView';
import type { PlatformAutoscaleExecuted } from '../generated/PlatformAutoscaleExecuted';
import type { PlatformAutoscaleSetForm } from '../generated/PlatformAutoscaleSetForm';
import type { PlatformAutoscaleSetPrepared } from '../generated/PlatformAutoscaleSetPrepared';
import type { PlatformEnvExecuted } from '../generated/PlatformEnvExecuted';
import type { PlatformEnvSetForm } from '../generated/PlatformEnvSetForm';
import type { PlatformEnvSetPrepared } from '../generated/PlatformEnvSetPrepared';
import type { PlatformFreezeExecuted } from '../generated/PlatformFreezeExecuted';
import type { PlatformFreezeForm } from '../generated/PlatformFreezeForm';
import type { PlatformFreezePrepared } from '../generated/PlatformFreezePrepared';
import type { PlatformRecheckArgs } from '../generated/PlatformRecheckArgs';
import type { PlatformRecheckExecuted } from '../generated/PlatformRecheckExecuted';
import type { PlatformReport } from '../generated/PlatformReport';
import type { PlatformRescueForm } from '../generated/PlatformRescueForm';
import type { PlatformRescuePrepared } from '../generated/PlatformRescuePrepared';
import type { PlatformUnfreezeExecuted } from '../generated/PlatformUnfreezeExecuted';
import type { PlatformUnfreezeForm } from '../generated/PlatformUnfreezeForm';
import type { PlatformUnfreezePrepared } from '../generated/PlatformUnfreezePrepared';
import type { PlatformUpgradeExecuted } from '../generated/PlatformUpgradeExecuted';
import type { PlatformUpgradeForm } from '../generated/PlatformUpgradeForm';
import type { PlatformUpgradePrepared } from '../generated/PlatformUpgradePrepared';
import type { RescueExecuted } from '../generated/RescueExecuted';
import type { JsonValue } from '../generated/serde_json/JsonValue';
import type { Handler, MockOps } from './ops';

type Review = Omit<PlanView, 'opId' | 'expiresAtMs' | 'gesture'>;

export interface PlatformMutationOverlay {
  autoscale?: AutoscaleMode;
  defaultEnvironment?: string;
  pin?: string | null;
  autoUpgrade?: boolean;
  lastUpstreamCheck?: string;
  overrides: Map<string, string | null>;
}

const VALID_AUTOSCALE_MODES: readonly AutoscaleMode[] = ['full', 'up-only', 'off'];

function hasExactKeys(obj: Record<string, unknown>, keys: readonly string[]): boolean {
  const actual = Object.keys(obj);
  return actual.length === keys.length && keys.every((k) => Object.hasOwn(obj, k));
}

function unwrapArgs(raw: unknown): Record<string, unknown> | null {
  if (typeof raw !== 'object' || raw === null) return null;
  const envelope = raw as Record<string, unknown>;
  if (
    !hasExactKeys(envelope, ['args']) ||
    typeof envelope.args !== 'object' ||
    envelope.args === null
  ) {
    return null;
  }
  return envelope.args as Record<string, unknown>;
}

function recheckArgsOf(raw: unknown): { args: PlatformRecheckArgs } | { invalid: string } {
  const a = unwrapArgs(raw);
  if (a === null || !hasExactKeys(a, ['target']) || typeof a.target !== 'string') {
    return { invalid: 'invalid args for op_start_platform_recheck' };
  }
  return { args: { target: a.target } };
}

function upgradeFormOf(raw: unknown): { args: PlatformUpgradeForm } | { invalid: string } {
  const a = unwrapArgs(raw);
  if (
    a === null ||
    !hasExactKeys(a, ['target', 'to', 'cached']) ||
    typeof a.target !== 'string' ||
    (a.to !== null && typeof a.to !== 'string') ||
    typeof a.cached !== 'boolean'
  ) {
    return { invalid: 'invalid args for op_start_platform_upgrade_prepare' };
  }
  return { args: { target: a.target, to: a.to, cached: a.cached } };
}

function freezeFormOf(raw: unknown): { args: PlatformFreezeForm } | { invalid: string } {
  const a = unwrapArgs(raw);
  if (
    a === null ||
    !hasExactKeys(a, ['target', 'component', 'version']) ||
    typeof a.target !== 'string' ||
    typeof a.component !== 'string' ||
    (a.version !== null && typeof a.version !== 'string')
  ) {
    return { invalid: 'invalid args for op_start_platform_freeze_prepare' };
  }
  return { args: { target: a.target, component: a.component, version: a.version } };
}

function unfreezeFormOf(raw: unknown): { args: PlatformUnfreezeForm } | { invalid: string } {
  const a = unwrapArgs(raw);
  if (
    a === null ||
    !hasExactKeys(a, ['target', 'component']) ||
    typeof a.target !== 'string' ||
    typeof a.component !== 'string'
  ) {
    return { invalid: 'invalid args for op_start_platform_unfreeze_prepare' };
  }
  return { args: { target: a.target, component: a.component } };
}

function rescueFormOf(raw: unknown): { args: PlatformRescueForm } | { invalid: string } {
  const a = unwrapArgs(raw);
  if (a === null || !hasExactKeys(a, ['target']) || typeof a.target !== 'string') {
    return { invalid: 'invalid args for op_start_platform_rescue_prepare' };
  }
  return { args: { target: a.target } };
}

function autoscaleFormOf(raw: unknown): { args: PlatformAutoscaleSetForm } | { invalid: string } {
  const a = unwrapArgs(raw);
  if (
    a === null ||
    !hasExactKeys(a, ['target', 'mode']) ||
    typeof a.target !== 'string' ||
    typeof a.mode !== 'string' ||
    !VALID_AUTOSCALE_MODES.includes(a.mode as AutoscaleMode)
  ) {
    return { invalid: 'invalid args for op_start_platform_autoscale_set_prepare' };
  }
  return { args: { target: a.target, mode: a.mode as AutoscaleMode } };
}

function envFormOf(raw: unknown): { args: PlatformEnvSetForm } | { invalid: string } {
  const a = unwrapArgs(raw);
  if (
    a === null ||
    !hasExactKeys(a, ['target', 'env']) ||
    typeof a.target !== 'string' ||
    typeof a.env !== 'string'
  ) {
    return { invalid: 'invalid args for op_start_platform_env_set_prepare' };
  }
  return { args: { target: a.target, env: a.env } };
}

export function applyPlatformOverlay(
  read: LiveRead<PlatformReport>,
  overlays: ReadonlyMap<string, PlatformMutationOverlay>,
  target: string,
): LiveRead<PlatformReport> {
  const overlay = overlays.get(target);
  if (
    overlay === undefined ||
    read.reach.status !== 'reached' ||
    read.report === null ||
    read.report.stack === null
  ) {
    return read;
  }
  const stack = structuredClone(read.report.stack);
  if (overlay.autoscale !== undefined) stack.defaults.autoscale = overlay.autoscale;
  if (overlay.defaultEnvironment !== undefined) {
    stack.defaults.defaultEnvironment = overlay.defaultEnvironment;
  }
  if (overlay.pin !== undefined) stack.pin = overlay.pin;
  if (overlay.autoUpgrade !== undefined) stack.autoUpgrade = overlay.autoUpgrade;
  if (overlay.lastUpstreamCheck !== undefined) {
    stack.view.versions.lastUpstreamCheck = overlay.lastUpstreamCheck;
  }
  for (const [component, pin] of overlay.overrides.entries()) {
    const existing = stack.components.rows.find((row) => row.name === component);
    if (existing !== undefined) {
      existing.frozenAt = pin;
    } else if (pin !== null) {
      stack.components.rows.push({
        name: component,
        version: null,
        frozenAt: pin,
      });
    }
  }
  return {
    ...read,
    report: {
      ...read.report,
      stack,
    },
  };
}

export function platformOpsHandlers({
  engine,
  overlays,
  trace,
}: {
  engine: MockOps;
  overlays: Map<string, PlatformMutationOverlay>;
  trace: (kind: string, id: string) => void;
}): Record<string, Handler> {
  const getOverlay = (target: string): PlatformMutationOverlay => {
    let entry = overlays.get(target);
    if (entry === undefined) {
      entry = { overrides: new Map() };
      overlays.set(target, entry);
    }
    return entry;
  };

  const holdPlan = (
    target: string,
    review: Review,
    destructive: boolean,
    run: () => JsonValue,
  ): PlanView =>
    engine.registerPlan(
      review,
      {
        end: () => {
          trace('platform-op-execute', `${review.title}:${target}`);
          return { result: run() };
        },
      },
      destructive ? 'os' : undefined,
    );

  const startOp = (target: string, traceKind: string, run: () => JsonValue): Promise<number> => {
    const opId = engine.startRead(`platform · ${target}`, target, {
      end: () => ({ result: run() }),
    });
    trace(traceKind, String(opId));
    return Promise.resolve(opId);
  };

  return {
    op_start_platform_recheck: (raw) => {
      const parsed = recheckArgsOf(raw);
      if ('invalid' in parsed) return Promise.reject(parsed.invalid);
      const { target } = parsed.args;
      return startOp(target, 'platform-recheck', () => {
        const entry = getOverlay(target);
        entry.lastUpstreamCheck = new Date().toISOString();
        const out: PlatformRecheckExecuted = { outcome: 'completed' };
        return out as unknown as JsonValue;
      });
    },

    op_start_platform_upgrade_prepare: (raw) => {
      const parsed = upgradeFormOf(raw);
      if ('invalid' in parsed) return Promise.reject(parsed.invalid);
      const { target, to, cached } = parsed.args;
      return startOp(target, 'platform-upgrade-prepare', () => {
        const trimmedTo = to === null ? null : to.trim();
        if (trimmedTo !== null && trimmedTo === '') {
          const invalid: PlatformUpgradePrepared = {
            prepare: 'invalid_input',
            detail: 'target version cannot be empty.',
          };
          return invalid as unknown as JsonValue;
        }
        const entry = getOverlay(target);
        const plan = holdPlan(
          target,
          {
            class: 'bounded',
            title:
              trimmedTo === null
                ? 'Upgrade platform stack to channel latest'
                : `Pin platform stack to ${trimmedTo}`,
            target,
            changes: [
              {
                kind: 'PlatformStack',
                object: 'apprafter-system/default',
                action: 'update',
                detail:
                  trimmedTo === null
                    ? 'spec.pin = null, spec.autoUpgrade = true'
                    : `spec.pin -> ${trimmedTo}`,
              },
            ],
          },
          false,
          () => {
            entry.pin = trimmedTo;
            if (trimmedTo === null) entry.autoUpgrade = true;
            if (!cached) entry.lastUpstreamCheck = new Date().toISOString();
            const out: PlatformUpgradeExecuted = {
              outcome: 'applied',
              to: trimmedTo,
              recheck: cached ? 'skipped_cached' : 'completed',
            };
            return out as unknown as JsonValue;
          },
        );
        const ready: PlatformUpgradePrepared = {
          prepare: 'ready',
          to: trimmedTo,
          cached,
          currentVersion: null,
          currentPin: entry.pin ?? null,
          plan,
        };
        return ready as unknown as JsonValue;
      });
    },

    op_start_platform_freeze_prepare: (raw) => {
      const parsed = freezeFormOf(raw);
      if ('invalid' in parsed) return Promise.reject(parsed.invalid);
      const { target, component, version } = parsed.args;
      return startOp(target, 'platform-freeze-prepare', () => {
        const comp = component.trim();
        if (comp === '') {
          const invalid: PlatformFreezePrepared = {
            prepare: 'invalid_input',
            detail: 'component name cannot be empty.',
          };
          return invalid as unknown as JsonValue;
        }
        const resolved = (version ?? '').trim() || '1.16.5';
        const resolvedFromCluster = version === null || version.trim() === '';
        const entry = getOverlay(target);
        const plan = holdPlan(
          target,
          {
            class: 'bounded',
            title: `Freeze platform component ${comp} at ${resolved}`,
            target,
            changes: [
              {
                kind: 'PlatformStack',
                object: 'apprafter-system/default',
                action: 'update',
                detail: `spec.overrides.${comp}.pin = ${resolved}`,
              },
            ],
          },
          false,
          () => {
            entry.overrides.set(comp, resolved);
            const out: PlatformFreezeExecuted = {
              outcome: 'applied',
              component: comp,
              version: resolved,
            };
            return out as unknown as JsonValue;
          },
        );
        const ready: PlatformFreezePrepared = {
          prepare: 'ready',
          component: comp,
          version: resolved,
          resolvedFromCluster,
          plan,
        };
        return ready as unknown as JsonValue;
      });
    },

    op_start_platform_unfreeze_prepare: (raw) => {
      const parsed = unfreezeFormOf(raw);
      if ('invalid' in parsed) return Promise.reject(parsed.invalid);
      const { target, component } = parsed.args;
      return startOp(target, 'platform-unfreeze-prepare', () => {
        const comp = component.trim();
        if (comp === '') {
          const invalid: PlatformUnfreezePrepared = {
            prepare: 'invalid_input',
            detail: 'component name cannot be empty.',
          };
          return invalid as unknown as JsonValue;
        }
        const entry = getOverlay(target);
        const previousPin = entry.overrides.get(comp) ?? null;
        const plan = holdPlan(
          target,
          {
            class: 'bounded',
            title: `Unfreeze platform component ${comp}`,
            target,
            changes: [
              {
                kind: 'PlatformStack',
                object: 'apprafter-system/default',
                action: 'update',
                detail: `spec.overrides.${comp} -> channel-managed`,
              },
            ],
          },
          false,
          () => {
            entry.overrides.set(comp, null);
            const out: PlatformUnfreezeExecuted = {
              outcome: 'applied',
              component: comp,
            };
            return out as unknown as JsonValue;
          },
        );
        const ready: PlatformUnfreezePrepared = {
          prepare: 'ready',
          component: comp,
          previousPin,
          plan,
        };
        return ready as unknown as JsonValue;
      });
    },

    op_start_platform_rescue_prepare: (raw) => {
      const parsed = rescueFormOf(raw);
      if ('invalid' in parsed) return Promise.reject(parsed.invalid);
      const { target } = parsed.args;
      return startOp(target, 'platform-rescue-prepare', () => {
        const plan = holdPlan(
          target,
          {
            class: 'destructive',
            title: `Rescue platform control plane on ${target}`,
            target,
            changes: [
              {
                kind: 'Application',
                object: 'argocd/platform',
                action: 'replace',
                detail:
                  'All AppRafter-managed Applications will temporarily lose Sync/Healthy state for a few reconcile cycles',
              },
              {
                kind: 'PlatformStack',
                object: 'apprafter-system/default',
                action: 'update',
                detail: 'Server-side apply PlatformStack/default (tier=1)',
              },
            ],
          },
          true,
          () => {
            const out: RescueExecuted = {
              outcome: 'completed',
              platformVersion: '0.2.80',
              tier: 1,
              stepsCompleted: 6,
            };
            return out as unknown as JsonValue;
          },
        );
        const ready: PlatformRescuePrepared = {
          prepare: 'ready',
          target,
          tier: 1,
          plan,
        };
        return ready as unknown as JsonValue;
      });
    },

    op_start_platform_autoscale_set_prepare: (raw) => {
      const parsed = autoscaleFormOf(raw);
      if ('invalid' in parsed) return Promise.reject(parsed.invalid);
      const { target, mode } = parsed.args;
      return startOp(target, 'platform-autoscale-set-prepare', () => {
        const entry = getOverlay(target);
        const plan = holdPlan(
          target,
          {
            class: 'bounded',
            title: `Set platform autoscale mode to ${mode}`,
            target,
            changes: [
              {
                kind: 'PlatformStack',
                object: 'apprafter-system/default',
                action: 'update',
                detail: `spec.resources.autoscale.mode -> ${mode}`,
              },
            ],
          },
          false,
          () => {
            entry.autoscale = mode;
            const out: PlatformAutoscaleExecuted = { outcome: 'applied', mode };
            return out as unknown as JsonValue;
          },
        );
        const ready: PlatformAutoscaleSetPrepared = {
          prepare: 'ready',
          mode,
          currentMode: entry.autoscale ?? null,
          plan,
        };
        return ready as unknown as JsonValue;
      });
    },

    op_start_platform_env_set_prepare: (raw) => {
      const parsed = envFormOf(raw);
      if ('invalid' in parsed) return Promise.reject(parsed.invalid);
      const { target, env } = parsed.args;
      return startOp(target, 'platform-env-set-prepare', () => {
        const trimmed = env.trim();
        if (trimmed === '') {
          const invalid: PlatformEnvSetPrepared = {
            prepare: 'invalid_input',
            detail: 'default environment cannot be empty.',
          };
          return invalid as unknown as JsonValue;
        }
        const entry = getOverlay(target);
        const plan = holdPlan(
          target,
          {
            class: 'bounded',
            title: `Set default environment to ${trimmed}`,
            target,
            changes: [
              {
                kind: 'PlatformStack',
                object: 'apprafter-system/default',
                action: 'update',
                detail: `spec.defaultEnvironment -> ${trimmed}`,
              },
            ],
          },
          false,
          () => {
            entry.defaultEnvironment = trimmed;
            const out: PlatformEnvExecuted = { outcome: 'applied', env: trimmed };
            return out as unknown as JsonValue;
          },
        );
        const ready: PlatformEnvSetPrepared = {
          prepare: 'ready',
          env: trimmed,
          currentEnv: entry.defaultEnvironment ?? null,
          plan,
        };
        return ready as unknown as JsonValue;
      });
    },
  };
}
