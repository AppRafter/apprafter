// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Rollback wire's mock half (WI-1116): the demo's own deterministic
// registrations/workload histories beside the strict validation boundary, kept
// out of d5.ts. The parser mirrors Rust's serde exactly — the form's four
// choices only, unknown fields refused, both choices REQUIRED and never
// defaulted, the scope's tag exactly `registration`/`workload` and the
// destination's INNER tag exactly `to` (`previous`, or `explicit` with its
// `value`) — the property's own name inside is an unknown tag, never an alias,
// and omitted or foreign data cannot widen or steer a rollback. The answer
// resolves the demo's own history: `previous` is the retained digest when the
// workload records one, else the previous Git revision — a workload choice is
// never silently widened onto the whole registration (the typed
// `widened_workload` refusal instead), an explicitly blank value stays the
// typed refusal (never re-read as "previous"), and a ready answer holds a REAL
// bounded plan whose ONE confirmed run answers the typed receipt — the patch
// REQUESTED, the pin PLACED — never a claim that anything synced or moved.
import type { AppRollbackDestination } from '../generated/AppRollbackDestination';
import type { AppRollbackForm } from '../generated/AppRollbackForm';
import type { AppRollbackScope } from '../generated/AppRollbackScope';
import type { PlanView } from '../generated/PlanView';
import type { WorkloadRef } from '../generated/WorkloadRef';

/** The review a ready answer holds, as `registerPlan` takes it. */
type Review = Omit<PlanView, 'opId' | 'expiresAtMs' | 'gesture'>;

/** One confirmed run's typed receipt body, as the wire carries it. */
type Receipt = Record<string, unknown>;

/** The demo's retained rollback answers for one registration. */
export interface DemoRollback {
  /** The registration's current `spec.source.targetRevision`. */
  readonly revision: string;
  /** The previous Git revision the registration's own history records. */
  readonly previous: string;
  /** The workload image the CR records, its repo, and the retained digest. */
  readonly pins: Record<
    string,
    { readonly current: string; readonly repo: string; readonly digest: string }
  >;
}

/**
 * The demo's own registrations/workload histories, per target: what the
 * cluster's answers record, so a `previous` choice resolves from THESE facts
 * and never from the caller's opinion. A registration this table does not
 * hold (the unlabelled `docs-prod`, nothing synced) has no history to resolve
 * — the typed `not_synced` refusal.
 */
export const ROLLBACKS: Record<string, Record<string, DemoRollback>> = {
  'prod-eu': {
    'web-prod': {
      revision: 'v1.2.3',
      previous: 'v1.2.2',
      pins: {
        web: {
          current: 'registry.example/web:1.4.0',
          repo: 'registry.example/web',
          digest: 'sha256:aaaa1111',
        },
        'web-worker': {
          current: 'registry.example/web-worker:0.9.1',
          repo: 'registry.example/web-worker',
          digest: 'sha256:bbbb2222',
        },
      },
    },
    'api-prod': {
      revision: 'v2.0.1',
      previous: 'v1.9.9',
      // Only `api` and `api-cron` retain history here: `api-worker`
      // retains NO digest, so a `previous` pin ask for it falls through
      // to the previous GIT revision — the typed widened refusal, never
      // a silent Git rollback of the whole bundle. `api-cron` already
      // RUNS its composed digest: a rollback to it is the typed no-op
      // refusal.
      pins: {
        api: {
          current: 'registry.example/api:2.0.0',
          repo: 'registry.example/api',
          digest: 'sha256:cccc3333',
        },
        'api-cron': {
          current: 'registry.example/api-cron@sha256:dddd4444',
          repo: 'registry.example/api-cron',
          digest: 'sha256:dddd4444',
        },
      },
    },
  },
};

/**
 * The Rollback wire (WI-1116), the validation boundary as Rust's serde is:
 * the four user-facing choices only — an unknown field is refused
 * (`deny_unknown_fields`), both closed choices are REQUIRED and never
 * defaulted. The scope's tag must be exactly `registration` (EMPTY — a
 * `workload` riding it is refused) or `workload` (exactly its workload); the
 * destination's INNER tag must be exactly `to` — `previous` (EMPTY) or
 * `explicit` (exactly its `value`). A `destination`-tagged object inside is
 * an unknown tag, never an alias.
 */
export const appRollbackArgsOf = (
  args: unknown,
): { args: AppRollbackForm } | { invalid: string } => {
  const a = (args ?? {}) as { args?: unknown };
  if (typeof a.args !== 'object' || a.args === null) {
    return { invalid: 'invalid args "args": the rollback form is required' };
  }
  const f = a.args as Record<string, unknown>;
  const extra = Object.keys(f).filter(
    (key) => !['target', 'registration', 'scope', 'destination'].includes(key),
  );
  if (extra.length > 0) {
    return { invalid: `invalid args "args.${extra[0]}": an unknown field` };
  }
  if (typeof f.target !== 'string' || f.target.length === 0) {
    return { invalid: 'invalid args "args.target": a named target is required' };
  }
  if (typeof f.registration !== 'string' || f.registration.length === 0) {
    return {
      invalid: 'invalid args "args.registration": the selected registration is required',
    };
  }
  if (typeof f.scope !== 'object' || f.scope === null) {
    return {
      invalid: 'invalid args "args.scope": the what-it-covers choice is required',
    };
  }
  const s = f.scope as Record<string, unknown>;
  const scopeExtra = (keep: string[]): string[] =>
    Object.keys(s).filter((key) => !keep.includes(key));
  let scope: AppRollbackScope;
  if (s.scope === 'registration') {
    const extraKeys = scopeExtra(['scope']);
    if (extraKeys.length > 0) {
      return { invalid: `invalid args "args.scope.${extraKeys[0]}": an unknown field` };
    }
    scope = { scope: 'registration' };
  } else if (s.scope === 'workload') {
    if (typeof s.workload !== 'string') {
      return {
        invalid: 'invalid args "args.scope.workload": the workload name is required',
      };
    }
    const extraKeys = scopeExtra(['scope', 'workload']);
    if (extraKeys.length > 0) {
      return { invalid: `invalid args "args.scope.${extraKeys[0]}": an unknown field` };
    }
    scope = { scope: 'workload', workload: s.workload };
  } else {
    return {
      invalid: 'invalid args "args.scope.scope": "registration" or "workload" is required',
    };
  }
  if (typeof f.destination !== 'object' || f.destination === null) {
    return { invalid: 'invalid args "args.destination": the where-to choice is required' };
  }
  const d = f.destination as Record<string, unknown>;
  const destExtra = (keep: string[]): string[] =>
    Object.keys(d).filter((key) => !keep.includes(key));
  let destination: AppRollbackDestination;
  if (d.to === 'previous') {
    const extraKeys = destExtra(['to']);
    if (extraKeys.length > 0) {
      return { invalid: `invalid args "args.destination.${extraKeys[0]}": an unknown field` };
    }
    destination = { to: 'previous' };
  } else if (d.to === 'explicit') {
    if (typeof d.value !== 'string') {
      return {
        invalid: 'invalid args "args.destination.value": the revision or digest is required',
      };
    }
    const extraKeys = destExtra(['to', 'value']);
    if (extraKeys.length > 0) {
      return { invalid: `invalid args "args.destination.${extraKeys[0]}": an unknown field` };
    }
    destination = { to: 'explicit', value: d.value };
  } else {
    return {
      invalid: 'invalid args "args.destination.to": "previous" or "explicit" is required',
    };
  }
  return { args: { target: f.target, registration: f.registration, scope, destination } };
};

/**
 * The resolved answer for a well-formed form over the demo's own histories:
 * a typed refusal holding NOTHING, or the bounded review and its ONE
 * confirmed run's receipt. A workload choice widens to a Git revision —
 * a bare `previous` with no retained digest, or an explicit non-digest —
 * only as the typed `widened_workload` refusal, never as a plan.
 */
export const appRollbackAnswer = (
  form: AppRollbackForm,
  demo: DemoRollback,
  tracked: readonly WorkloadRef[],
):
  | { prepare: 'refused'; why: Receipt }
  | { prepare: 'ready'; review: Review; run: () => { result: Receipt } } => {
  const refused = (why: Receipt): { prepare: 'refused'; why: Receipt } => ({
    prepare: 'refused',
    why,
  });
  // Nothing synced: no history, no tracked CR, nothing to resolve a
  // rollback against — the typed refusal, whatever the choices were.
  if (tracked.length === 0) {
    return refused({
      why: 'not_synced',
      selected: form.registration,
      workload: form.scope.scope === 'workload' ? form.scope.workload : null,
    });
  }
  const explicitRevision = (value: string): string | null => {
    const trimmed = value.trim();
    return trimmed.length === 0 ? null : trimmed;
  };
  // The ONE write's receipt: the patch REQUESTED (Argo CD re-renders in its
  // own reconcile cycle — never a claim that anything synced) or the pin
  // PLACED (the operator moves the image — never a claim it rolled out).
  const gitAnswer = (
    to: string,
  ): { prepare: 'ready'; review: Review; run: () => { result: Receipt } } => ({
    prepare: 'ready',
    review: {
      class: 'bounded',
      title: `Roll back application '${form.registration}' to revision '${to}'`,
      target: form.target,
      changes: [
        {
          kind: 'ArgoApplication',
          object: form.registration,
          action: 'update' as const,
          detail: `Git revision ${demo.revision} → ${to}`,
        },
        ...tracked.map((row) => ({
          kind: 'Application',
          object: row.name,
          action: 'update' as const,
          detail: `namespace ${row.namespace} — re-renders with the registration's revision`,
        })),
      ],
    },
    run: () => ({
      result: {
        rollback: 'git_revision',
        application: form.registration,
        from: demo.revision,
        to,
        at: new Date().toISOString(),
        patch: { patch: 'requested' },
      },
    }),
  });
  const pinAnswer = (
    workload: string,
    namespace: string | null,
    pin: { readonly current: string; readonly repo: string; readonly digest: string },
    digest: string,
  ):
    | { prepare: 'ready'; review: Review; run: () => { result: Receipt } }
    | { prepare: 'refused'; why: Receipt } => {
    const reference = `${pin.repo}@${digest}`;
    if (pin.current === reference) {
      // Already running the composed target: a no-op, and "rolled back"
      // over an image that never moved is a lie.
      return refused({ why: 'no_op_pin', workload, current: pin.current });
    }
    return {
      prepare: 'ready',
      review: {
        class: 'bounded',
        title: `Roll back workload '${workload}' of application '${form.registration}' to a pinned digest`,
        target: form.target,
        changes: [
          {
            kind: 'Application',
            object: workload,
            action: 'update' as const,
            detail: `namespace ${namespace} — ${pin.current} → pinned ${reference} — stops following its tag until Unpin`,
          },
        ],
      },
      run: () => ({
        result: {
          rollback: 'image_pin',
          application: form.registration,
          workload,
          namespace,
          current: pin.current,
          reference,
          at: new Date().toISOString(),
          pin: { pin: 'pinned' },
        },
      }),
    };
  };
  const widened = (cause: Receipt, asked: string, revision: string, workloads: number) =>
    refused({
      why: 'widened_workload',
      cause,
      asked,
      revision,
      application: form.registration,
      workloads,
    });

  if (form.scope.scope === 'registration') {
    if (form.destination.to === 'previous') {
      return gitAnswer(demo.previous);
    }
    const to = explicitRevision(form.destination.value);
    if (to === null) {
      // An explicitly blank value stays the CLI's own typed refusal —
      // never re-read as "previous".
      return refused({ why: 'unusable_revision', to: form.destination.value.trim() });
    }
    if (to === demo.revision) {
      return refused({
        why: 'no_op_revision',
        application: form.registration,
        current: demo.revision,
        target: to,
      });
    }
    return gitAnswer(to);
  }
  const asked = form.scope.workload;
  const place = tracked.find((row) => row.name === asked);
  if (place === undefined) {
    return refused({
      why: 'unknown_workload',
      asked,
      available: tracked.map((row) => row.name),
    });
  }
  const pin = demo.pins[asked];
  if (form.destination.to === 'explicit') {
    const value = form.destination.value.trim();
    if (value.length === 0) {
      return refused({ why: 'unusable_revision', to: form.destination.value.trim() });
    }
    if (value.startsWith('sha256:')) {
      if (pin === undefined) {
        // The demo's CR records no image for this workload, so no repo
        // exists to compose the pin against — nothing is invented.
        return refused({ why: 'unplaceable_workload', workload: asked });
      }
      return pinAnswer(asked, place.namespace, pin, value);
    }
    // An explicit revision is a GIT rollback — the named workload would
    // silently get the whole bundle: the typed refusal, never the plan.
    return widened({ fell_to: 'explicit_revision', to: value }, asked, value, tracked.length);
  }
  // A bare `previous` pins the retained digest; without one it falls
  // through to the previous GIT revision — refused, never widened.
  if (pin !== undefined) {
    return pinAnswer(asked, place.namespace, pin, pin.digest);
  }
  return widened({ fell_to: 'bare_fall_through' }, asked, demo.previous, tracked.length);
};
