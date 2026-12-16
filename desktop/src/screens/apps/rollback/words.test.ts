// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Rollback mount's words, against their typed arms (WI-1117): a requested patch is never
// a completed sync, a placed pin is never a moved image, every widened/no-op/foreign-owner
// refusal names its why and claims no write, and a refused execute never words itself as a
// write. Pure words: no IPC, no React, no mounting.
import { describe, expect, test } from 'bun:test';
import type { NoRollbackExecution } from '../../../ipc/generated/NoRollbackExecution';
import type { NoRollbackPlan } from '../../../ipc/generated/NoRollbackPlan';
import {
  noRollbackExecutionLine,
  noRollbackPlanLine,
  pinApplyWords,
  preparedRollbackRefusalLine,
  revisionPatchWords,
} from './words';

describe('noRollbackPlanLine — the prepare typed ends', () => {
  test('not_synced says both shapes: no workload named, and a named workload none', () => {
    const bare = noRollbackPlanLine({ why: 'not_synced', selected: 'docs-prod', workload: null });
    expect(bare).toContain('“docs-prod” has not synced yet');
    expect(bare).toContain('nothing was reviewed and nothing was written');
    const named = noRollbackPlanLine({
      why: 'not_synced',
      selected: 'docs-prod',
      workload: 'docs',
    });
    expect(named).toContain('deploys no workload “docs”');
  });

  test('git_owned_pin names the manifest owner and the revert it avoids', () => {
    const line = noRollbackPlanLine({ why: 'git_owned_pin', workload: 'web' });
    expect(line).toContain('“web” declares its image pin in its own manifest');
    expect(line).toContain('next sync would revert');
    expect(line).toContain('nothing was written');
  });

  test('widened_workload names the fall-through and the bundle it would move — never sent', () => {
    const bare = noRollbackPlanLine({
      why: 'widened_workload',
      cause: { fell_to: 'bare_fall_through' },
      asked: 'api-worker',
      revision: 'v1.9.9',
      application: 'api-prod',
      workloads: 3,
    });
    expect(bare).toContain('no retained image answers for workload “api-worker”');
    expect(bare).toContain('all 3 workloads of api-prod');
    const explicit = noRollbackPlanLine({
      why: 'widened_workload',
      cause: { fell_to: 'explicit_revision', to: 'v1.2.2' },
      asked: 'api',
      revision: 'v1.2.2',
      application: 'api-prod',
      workloads: 3,
    });
    expect(explicit).toContain('“v1.2.2” is a Git revision');
    expect(explicit).toContain('cannot be held to workload “api” alone');
  });

  test('no-ops and foreign owners refuse in their own words, claiming no write', () => {
    expect(
      noRollbackPlanLine({ why: 'no_op_pin', workload: 'web', current: 'reg/web:1.4.0' }),
    ).toContain('already running reg/web:1.4.0');
    expect(
      noRollbackPlanLine({
        why: 'no_op_revision',
        application: 'web-prod',
        current: 'v1.2.3',
        target: 'v1.2.3',
      }),
    ).toContain('would change nothing');
    expect(
      noRollbackPlanLine({ why: 'foreign_pin_owner', workload: 'web', manager: 'argocd' }),
    ).toContain('held by another manager (“argocd”)');
    expect(noRollbackPlanLine({ why: 'unresolvable_pin_ownership', workload: 'web' })).toContain(
      'did not resolve an owner',
    );
  });
});

describe('receipt words — requested is not a sync, placed is not a rollout, unknown stays a fact', () => {
  const gitAbout = { application: 'web-prod', namespace: 'argocd', target: 'prod-eu' };
  const pinAbout = { workload: 'web', namespace: 'web-ns', target: 'prod-eu' };
  test('each patch fact says exactly what it is', () => {
    expect(revisionPatchWords({ patch: 'requested' }, gitAbout)).toContain('not a completed sync');
    expect(revisionPatchWords({ patch: 'conflict' }, gitAbout)).toContain(
      'the patch was not applied',
    );
    expect(revisionPatchWords({ patch: 'unknown' }, gitAbout)).toContain('no verdict');
    expect(revisionPatchWords({ patch: 'not_attempted' }, gitAbout)).toContain('not attempted');
  });

  test('a definitive patch refusal names its own request and scope (WI-1168)', () => {
    const line = revisionPatchWords({ patch: 'refused', kind: 'forbidden' }, gitAbout);
    expect(line).toContain('refused (forbidden)');
    expect(line).toContain("the revision patch on Argo CD Application 'web-prod'");
    expect(line).toContain("in namespace 'argocd' on target 'prod-eu'");
    expect(line).toContain(
      '(this request needs patch on applications.argoproj.io in that namespace)',
    );
    expect(line).toContain('This revision patch did not go through');
    expect(line).not.toContain('undefined');
  });

  test('each pin fact says exactly what it is, and the tag-living-on fact is said', () => {
    expect(pinApplyWords({ pin: 'pinned' }, pinAbout)).toContain('pin placed');
    expect(pinApplyWords({ pin: 'pinned' }, pinAbout)).toContain('not a completed rollout');
    expect(pinApplyWords({ pin: 'conflict' }, pinAbout)).toContain('the pin was not applied');
    expect(pinApplyWords({ pin: 'unknown' }, pinAbout)).toContain('no verdict');
    expect(pinApplyWords({ pin: 'not_attempted' }, pinAbout)).toContain('not attempted');
  });

  test('a definitive pin refusal distinguishes authentication from permission (WI-1168)', () => {
    const authn = pinApplyWords({ pin: 'refused', kind: 'unauthorized' }, pinAbout);
    expect(authn).toContain('refused (unauthorized)');
    expect(authn).toContain("the pin apply on Application CR 'web'");
    expect(authn).toContain("in namespace 'web-ns' on target 'prod-eu'");
    expect(authn).toContain('the credential was not accepted — sign in again');
    const permission = pinApplyWords({ pin: 'refused', kind: 'forbidden' }, pinAbout);
    expect(permission).toContain('the account lacks that right');
    expect(permission).toContain(
      '(this request needs patch on applications.apprafter.io in that namespace)',
    );
  });
});

describe('noRollbackExecutionLine — a confirmed execute’s typed ends', () => {
  test('wrong_target and changed review claim no write', () => {
    const wrong: NoRollbackExecution = {
      refused: 'wrong_target',
      expected: 'prod-eu',
      carried: 'dev',
    };
    expect(noRollbackExecutionLine(wrong)).toContain('prepared on dev');
    expect(noRollbackExecutionLine(wrong)).toContain('Nothing was executed');
    const changed: NoRollbackExecution = {
      refused: 'no_longer_as_reviewed',
      about: 'web-prod',
    };
    expect(noRollbackExecutionLine(changed)).toContain('“web-prod” changed');
    expect(noRollbackExecutionLine(changed)).toContain('new review');
  });

  test('a pin manager holding other fields is refused before the apply', () => {
    const why: NoRollbackExecution = {
      refused: 'pin_manager_owns_other_fields',
      workload: 'web',
    };
    expect(noRollbackExecutionLine(why)).toContain('more than the two pin annotations');
    expect(noRollbackExecutionLine(why)).toContain('nothing was written');
  });

  test('review_refused carries the prepare’s own typed why', () => {
    const why: NoRollbackExecution = {
      refused: 'review_refused',
      why: { why: 'missing', selected: 'web-prod' },
    };
    expect(noRollbackExecutionLine(why)).toBe(
      noRollbackPlanLine({ why: 'missing', selected: 'web-prod' }),
    );
  });
});

describe('preparedRollbackRefusalLine', () => {
  test('a refused prepare answers the typed why; a ready arm is never worded as a refusal', () => {
    const refused: Parameters<typeof preparedRollbackRefusalLine>[0] = {
      prepare: 'refused',
      why: { why: 'unusable_revision', to: 'main:dev' },
    };
    expect(preparedRollbackRefusalLine(refused)).toContain('not a usable revision or digest');
    const ready: Parameters<typeof preparedRollbackRefusalLine>[0] = {
      prepare: 'ready',
      plan: {
        opId: 1,
        class: 'bounded',
        title: "Roll back application 'web-prod' to revision 'v1.2.2'",
        changes: [],
        target: 'prod-eu',
        expiresAtMs: 0,
        gesture: 'none',
      },
    };
    expect(preparedRollbackRefusalLine(ready)).toContain('nothing was written');
  });
});

test('a NoRollbackPlan line never claims a write happened', () => {
  const whys: NoRollbackPlan[] = [
    { why: 'invalid_name', name: ' ' },
    { why: 'missing', selected: 'gone-prod' },
    { why: 'unknown_workload', asked: 'x', available: [] },
    { why: 'duplicate_workload', name: 'twin' },
    { why: 'ambiguous_workload', candidates: ['a', 'b'] },
    { why: 'unplaceable_workload', workload: 'ghost' },
    { why: 'not_synced', selected: 'docs-prod', workload: null },
    { why: 'unholdable_identity', object: 'registration' },
    {
      why: 'widened_workload',
      cause: { fell_to: 'bare_fall_through' },
      asked: 'api',
      revision: 'v1',
      application: 'api-prod',
      workloads: 3,
    },
    { why: 'no_op_revision', application: 'web-prod', current: 'v1', target: 'v1' },
    { why: 'unresolvable_pin_ownership', workload: 'web' },
    { why: 'git_owned_pin', workload: 'web' },
    { why: 'foreign_pin_owner', workload: 'web', manager: 'argocd' },
    { why: 'no_op_pin', workload: 'web', current: 'reg/web:1.4.0' },
    { why: 'unusable_revision', to: null },
  ];
  for (const why of whys) {
    const line = noRollbackPlanLine(why);
    expect(line.includes('nothing was written') || line.includes('would change nothing')).toBe(
      true,
    );
  }
});
