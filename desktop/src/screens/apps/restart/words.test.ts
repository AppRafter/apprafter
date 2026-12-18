// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Restart mount's words, against their typed arms (WI-1111): the zero/restore refusal
// names every idle cause and the live siblings' per-workload retry, an unknown roll or
// record stays an explicit no-verdict (never a success, never a failure), an absent CR is
// its own fact beside the roll, and the execute refusals never word a refusal as a write.
// Pure words: no IPC, no React, no mounting.
import { describe, expect, test } from 'bun:test';
import type { NoRestartExecution } from '../../../ipc/generated/NoRestartExecution';
import type { NoRestartPlan } from '../../../ipc/generated/NoRestartPlan';
import type { RecordFact } from '../../../ipc/generated/RecordFact';
import type { RestartApplied } from '../../../ipc/generated/RestartApplied';
import type { RestartReview } from '../../../ipc/generated/RestartReview';
import type { RollFact } from '../../../ipc/generated/RollFact';
import type { WorkloadRestart } from '../../../ipc/generated/WorkloadRestart';
import {
  noRestartExecutionLine,
  noRestartPlanLine,
  preparedRestartRefusalLine,
  receiptRow,
  recordWords,
  restartTemplateFacts,
  rollWords,
} from './words';

const idleZero: WorkloadRestart = {
  name: 'jobs',
  namespace: 'web',
  replicas: 0,
  paused_on: null,
  pre_restore_replicas: null,
};
const idleRestore: WorkloadRestart = {
  name: 'db',
  namespace: 'web',
  replicas: 3,
  paused_on: null,
  pre_restore_replicas: '3',
};
const liveOne: WorkloadRestart = {
  name: 'web',
  namespace: 'web',
  replicas: 3,
  paused_on: null,
  pre_restore_replicas: null,
};
const refusedReview: RestartReview = {
  review: 'refused',
  application: 'web-prod',
  idle: [idleZero, idleRestore],
  live: [liveOne],
};

describe('noRestartPlanLine — the prepare typed ends', () => {
  test('nothing_to_replace names every idle cause and the per-workload retry, never a write', () => {
    const line = noRestartPlanLine({ why: 'nothing_to_replace', review: refusedReview });
    expect(line).toContain('refused before anything was written');
    expect(line).toContain('“jobs” is scaled to zero');
    expect(line).toContain('“db” is mid-restore — its pre-restore replica count (3) is recorded');
    expect(line).toContain('(web) can still be restarted one by one');
  });

  test('missing says the exact selection and that nothing was reviewed', () => {
    const line = noRestartPlanLine({ why: 'missing', selected: 'web-prod' });
    expect(line).toContain('“web-prod”');
    expect(line).toContain('nothing was reviewed and nothing was written');
  });

  test('unknown_workload names the ask and the available names — no guessing past them', () => {
    const line = noRestartPlanLine({
      why: 'unknown_workload',
      asked: 'weeb',
      available: ['web', 'web-worker'],
    });
    expect(line).toContain('“weeb”');
    expect(line).toContain('web, web-worker');
  });
});

describe('receipt words — requested is never a finished rollout, unknown stays a verdict-free fact', () => {
  const about = { workload: 'web', namespace: 'web', target: 'prod-eu' };
  test('a requested roll and the record beside it', () => {
    expect(rollWords({ roll: 'requested' }, about)).toContain('not a finished rollout');
    expect(recordWords({ record: 'recorded' }, about)).toContain('record was written');
  });

  test('an absent CR is its own fact beside the roll', () => {
    expect(recordWords({ record: 'absent' }, about)).toContain('no record to write');
  });

  test('a definitive refusal names its own request and scope (WI-1168): permission vs authentication, the object, namespace and target, the needed right — and the outcome stays scoped to this apply', () => {
    const refusedRecord = recordWords({ record: 'refused', kind: 'forbidden' }, about);
    expect(refusedRecord).toContain('refused (forbidden)');
    expect(refusedRecord).toContain("the record apply on Application CR 'web'");
    expect(refusedRecord).toContain("in namespace 'web' on target 'prod-eu'");
    expect(refusedRecord).toContain(
      '(this request needs patch on applications.apprafter.io in that namespace)',
    );
    expect(refusedRecord).toContain('the account lacks that right');
    expect(refusedRecord).toContain('This record apply did not go through');
    const refusedRoll = rollWords({ roll: 'refused', kind: 'unauthorized' }, about);
    expect(refusedRoll).toContain('refused (unauthorized)');
    expect(refusedRoll).toContain("the roll apply on Deployment 'web'");
    expect(refusedRoll).toContain('(this request needs patch on deployments in that namespace)');
    expect(refusedRoll).toContain('the credential was not accepted — sign in again');
    // The refusal never claims a cluster-wide state, and never asks for a retry.
    expect(refusedRecord).not.toContain('nothing changed');
    expect(refusedRecord).toContain('nothing is re-sent here');
  });

  test('a receipt without the scope fields words them as absent, never as undefined (WI-1168)', () => {
    const line = recordWords(
      { record: 'refused', kind: 'forbidden' },
      {
        workload: 'web',
        namespace: 'web',
        target: null,
      },
    );
    expect(line).not.toContain('undefined');
    expect(line).not.toContain('on target');
    expect(line).toContain("in namespace 'web'");
  });

  test('unknown and not_attempted never read as done', () => {
    const unknownRoll: RollFact = { roll: 'unknown' };
    const unknownRecord: RecordFact = { record: 'unknown' };
    expect(rollWords(unknownRoll, about)).toContain('no verdict');
    expect(recordWords(unknownRecord, about)).toContain('no verdict');
    expect(rollWords({ roll: 'not_attempted' }, about)).toContain('not attempted');
  });

  test('receiptRow holds roll and record as separate columns, with the run target from the receipt', () => {
    const applied: RestartApplied = {
      restarted: 'applied',
      at: '2026-11-29T12:00:00Z',
      receipts: [
        {
          workload: 'web',
          namespace: 'web',
          target: 'prod-eu',
          roll: { roll: 'requested' },
          record: { record: 'refused', kind: 'unauthorized' },
        },
      ],
    };
    const receipt = applied.restarted === 'applied' ? applied.receipts[0] : undefined;
    if (receipt === undefined) throw new Error('expected receipts');
    const row = receiptRow(receipt, receipt.target);
    expect(row.workload).toBe('web');
    expect(row.namespace).toBe('web');
    expect(row.roll).toContain('roll requested');
    expect(row.record).toContain('unauthorized');
    expect(row.record).toContain("on target 'prod-eu'");
  });
});

describe('noRestartExecutionLine — a confirmed execute refusals', () => {
  test('wrong_target refuses before anything is said to have run', () => {
    const why: NoRestartExecution = {
      refused: 'wrong_target',
      expected: 'prod-eu',
      carried: 'dev',
    };
    expect(noRestartExecutionLine(why)).toContain('prepared on dev');
    expect(noRestartExecutionLine(why)).toContain('Nothing was executed');
  });

  test('no_longer_as_reviewed names the changed identity and asks for a new review', () => {
    const why: NoRestartExecution = { refused: 'no_longer_as_reviewed', about: 'web-prod' };
    expect(noRestartExecutionLine(why)).toContain('“web-prod” changed');
    expect(noRestartExecutionLine(why)).toContain('new review');
  });

  test('review_refused carries the prepare own typed why', () => {
    const why: NoRestartExecution = {
      refused: 'review_refused',
      why: { why: 'missing', selected: 'web-prod' },
    } as NoRestartExecution;
    expect(noRestartExecutionLine(why)).toBe(
      noRestartPlanLine({ why: 'missing', selected: 'web-prod' }),
    );
  });
});

describe('preparedRestartRefusalLine', () => {
  test('a refused prepare answers the typed why; a ready arm is never worded as a refusal', () => {
    const refused: Parameters<typeof preparedRestartRefusalLine>[0] = {
      prepare: 'refused',
      why: { why: 'missing', selected: 'web-prod' },
    };
    expect(preparedRestartRefusalLine(refused)).toBe(
      noRestartPlanLine({ why: 'missing', selected: 'web-prod' }),
    );
    const ready: Parameters<typeof preparedRestartRefusalLine>[0] = {
      prepare: 'ready',
      plan: {
        opId: 1,
        class: 'bounded',
        title: 'Restart application · web-prod',
        changes: [],
        target: 'prod-eu',
        expiresAtMs: 0,
        gesture: 'none',
      },
    };
    expect(preparedRestartRefusalLine(ready)).toContain('nothing was written');
  });
});

test('a NoRestartPlan line never claims a write happened', () => {
  const whys: NoRestartPlan[] = [
    { why: 'invalid_name', name: ' ' },
    { why: 'missing', selected: 'gone-prod' },
    { why: 'no_observed_inventory', selected: 'docs-prod' },
    { why: 'raw_workloads', selected: 'raw-prod' },
    { why: 'unknown_workload', asked: 'x', available: [] },
    { why: 'unplaceable_workload', workload: 'ghost' },
    { why: 'duplicate_workload', name: 'twin' },
    { why: 'missing_deployment', workload: 'web', namespace: 'web' },
    { why: 'unholdable_identity', workload: null, object: 'registration' },
    { why: 'nothing_to_replace', review: refusedReview },
  ];
  for (const why of whys) {
    const line = noRestartPlanLine(why);
    expect(
      line.includes('nothing was written') || line.includes('refused before anything was written'),
    ).toBe(true);
  }
});

describe('restartTemplateFacts — the review’s two remediation facts (WI-1167)', () => {
  test('the env refresh is said on the current template, exactly the CLI’s words', () => {
    expect(restartTemplateFacts[0]).toBe(
      'The pod template does not change: the new pods start from the spec that is already applied, so they pick up Secret and ConfigMap values that changed since the old pods started.',
    );
  });

  test('the failing-probe misuse is named, never promised a repair', () => {
    expect(restartTemplateFacts[1]).toBe(
      'It is not a remedy for failing probes — a pod that crashes on this template will crash again on it.',
    );
  });
});
