// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Platform-scope MigrationPlan rejection wire's mock half (D.7, WI-1182): strict
// argument parsing (`deny_unknown_fields`: only target/namespace/name), shared
// `planPhases` tracking with `d5.ts`, scope gating on `spec.scope.type === 'platform'`
// (NEVER by namespace), and `'os'`-gesture bounded confirmation.
import type { MigrationPlanDetail } from '../generated/MigrationPlanDetail';
import type { MigrationRejectExecuted } from '../generated/MigrationRejectExecuted';
import type { MigrationRejectForm } from '../generated/MigrationRejectForm';
import type { NamedPlan } from '../generated/NamedPlan';
import type { NoMigrationRejection } from '../generated/NoMigrationRejection';
import type { PlanView } from '../generated/PlanView';

type Review = Omit<PlanView, 'opId' | 'expiresAtMs' | 'gesture'>;

export const migrationRejectArgsOf = (
  args: unknown,
): { args: MigrationRejectForm } | { invalid: string } => {
  const a = (args ?? {}) as { args?: unknown };
  if (typeof a.args !== 'object' || a.args === null || Array.isArray(a.args)) {
    return { invalid: 'invalid args "args": the migration reject form is required' };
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

export const migrationRejectAnswer = (
  form: MigrationRejectForm,
  planFor: (target: string, namespace: string, name: string) => NamedPlan,
  recordRejection: (target: string, namespace: string, name: string) => void,
):
  | { prepare: 'refused'; why: NoMigrationRejection }
  | {
      prepare: 'ready';
      detail: MigrationPlanDetail;
      review: Review;
      run: () => { result: MigrationRejectExecuted };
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
  if (detail.phase !== null && detail.phase !== 'pending-approval') {
    return {
      prepare: 'refused',
      why: {
        why: 'not_pending',
        namespace: ns,
        name,
        observed: detail.phase,
      },
    };
  }
  if (detail.scope.scopeType !== 'platform') {
    return {
      prepare: 'refused',
      why: {
        why: 'unsupported_scope',
        namespace: ns,
        name,
        ...(detail.scope.scopeType !== null &&
          detail.scope.scopeType !== '' && { observedScope: detail.scope.scopeType }),
      },
    };
  }
  if (detail.phase !== 'pending-approval') {
    return {
      prepare: 'refused',
      why: {
        why: 'not_pending',
        namespace: ns,
        name,
      },
    };
  }
  const review: Review = {
    class: 'bounded',
    title: `Reject migration plan '${name}' in '${ns}'`,
    target: form.target,
    changes: [
      {
        kind: 'MigrationPlan',
        object: name,
        action: 'update',
        detail:
          'Writes status.phase = rejected on this reviewed platform MigrationPlan; the admission webhook or controller may still refuse external status writes.',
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
            reject: 'refused',
            why: { refused: 'review_refused', why: { why: 'missing', namespace: ns, name } },
          },
        };
      }
      if (fresh.detail.phase !== null && fresh.detail.phase !== 'pending-approval') {
        return {
          result: {
            reject: 'refused',
            why: {
              refused: 'review_refused',
              why: {
                why: 'not_pending',
                namespace: ns,
                name,
                observed: fresh.detail.phase,
              },
            },
          },
        };
      }
      if (fresh.detail.scope.scopeType !== 'platform') {
        return {
          result: {
            reject: 'refused',
            why: {
              refused: 'review_refused',
              why: {
                why: 'unsupported_scope',
                namespace: ns,
                name,
                ...(fresh.detail.scope.scopeType !== null &&
                  fresh.detail.scope.scopeType !== '' && {
                    observedScope: fresh.detail.scope.scopeType,
                  }),
              },
            },
          },
        };
      }
      if (fresh.detail.phase !== 'pending-approval') {
        return {
          result: {
            reject: 'refused',
            why: { refused: 'review_refused', why: { why: 'not_pending', namespace: ns, name } },
          },
        };
      }
      recordRejection(form.target, ns, name);
      return {
        result: {
          reject: 'patched',
          target: form.target,
          namespace: ns,
          name,
          rejection: { rejection: 'recorded' },
        },
      };
    },
  };
};
