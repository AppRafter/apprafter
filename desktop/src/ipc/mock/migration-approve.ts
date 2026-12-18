// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The MigrationPlan approval wire's mock half (D.7, WI-1185): strict argument
// parsing matching Rust's serde (`deny_unknown_fields`, only target/namespace/name),
// live phase tracking shared with `migration_plans` / `migration_plan` in `d5.ts`,
// and re-verification at execute time with an `'os'`-gesture bounded plan.
import type { MigrationApproveExecuted } from '../generated/MigrationApproveExecuted';
import type { MigrationApproveForm } from '../generated/MigrationApproveForm';
import type { MigrationPlanDetail } from '../generated/MigrationPlanDetail';
import type { NamedPlan } from '../generated/NamedPlan';
import type { NoMigrationApproval } from '../generated/NoMigrationApproval';
import type { PlanView } from '../generated/PlanView';

type Review = Omit<PlanView, 'opId' | 'expiresAtMs' | 'gesture'>;

export const migrationPlanKey = (target: string, namespace: string, name: string): string =>
  `${target}\0${namespace}\0${name}`;

export function seedPlanPhases(): Map<string, string | null> {
  return new Map<string, string | null>([
    [migrationPlanKey('prod-eu', 'shop', 'shop-1'), 'pending-approval'],
    [migrationPlanKey('prod-eu', 'other', 'shop-1'), 'pending-approval'],
    [migrationPlanKey('prod-eu', 'apprafter-system', 'platform-bump'), 'completed'],
  ]);
}

export const migrationApproveArgsOf = (
  args: unknown,
): { args: MigrationApproveForm } | { invalid: string } => {
  const a = (args ?? {}) as { args?: unknown };
  if (typeof a.args !== 'object' || a.args === null || Array.isArray(a.args)) {
    return { invalid: 'invalid args "args": the migration approve form is required' };
  }
  const f = a.args as Record<string, unknown>;
  const extra = Object.keys(f).filter((key) => !['target', 'namespace', 'name'].includes(key));
  if (extra.length > 0) {
    return { invalid: `invalid args "args.${extra[0]}": an unknown field` };
  }
  if (typeof f.target !== 'string' || f.target.length === 0) {
    return { invalid: 'invalid args "args.target": a named target is required' };
  }
  if (typeof f.namespace !== 'string') {
    return { invalid: 'invalid args "args.namespace": the plan namespace is required' };
  }
  if (typeof f.name !== 'string') {
    return { invalid: 'invalid args "args.name": the plan name is required' };
  }
  return { args: { target: f.target, namespace: f.namespace, name: f.name } };
};

export const migrationApproveAnswer = (
  form: MigrationApproveForm,
  planFor: (target: string, namespace: string, name: string) => NamedPlan,
  recordApproval: (target: string, namespace: string, name: string) => void,
):
  | { prepare: 'refused'; why: NoMigrationApproval }
  | {
      prepare: 'ready';
      detail: MigrationPlanDetail;
      review: Review;
      run: () => { result: MigrationApproveExecuted };
    } => {
  const ns = form.namespace.trim();
  const name = form.name.trim();
  if (ns.length === 0 || name.length === 0) {
    return {
      prepare: 'refused',
      why: { why: 'missing', namespace: ns, name },
    };
  }
  const current = planFor(form.target, ns, name);
  if (current.plan === 'missing') {
    return {
      prepare: 'refused',
      why: { why: 'missing', namespace: ns, name },
    };
  }
  const { detail } = current;
  if (detail.phase !== 'pending-approval') {
    return {
      prepare: 'refused',
      why: {
        why: 'not_pending',
        namespace: ns,
        name,
        ...(detail.phase !== null && { observed: detail.phase }),
      },
    };
  }
  const review: Review = {
    class: 'bounded',
    title: `Approve migration plan '${name}' in '${ns}'`,
    target: form.target,
    changes: [
      {
        kind: 'MigrationPlan',
        object: name,
        action: 'update',
        detail:
          'Writes status.phase = approved on this reviewed MigrationPlan; controller executes afterwards.',
      },
    ],
  };
  return {
    prepare: 'ready',
    detail,
    review,
    run: () => {
      const fresh = planFor(form.target, ns, name);
      if (fresh.plan === 'missing') {
        return {
          result: {
            approve: 'refused',
            why: { refused: 'review_refused', why: { why: 'missing', namespace: ns, name } },
          },
        };
      }
      if (fresh.detail.phase !== 'pending-approval') {
        return {
          result: {
            approve: 'refused',
            why: {
              refused: 'review_refused',
              why: {
                why: 'not_pending',
                namespace: ns,
                name,
                ...(fresh.detail.phase !== null && { observed: fresh.detail.phase }),
              },
            },
          },
        };
      }
      recordApproval(form.target, ns, name);
      return {
        result: {
          approve: 'patched',
          target: form.target,
          namespace: ns,
          name,
          approval: { approval: 'recorded' },
        },
      };
    },
  };
};
