// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// One exact MigrationPlan's read-only page (D.7, WI-1180) against typed literals: the
// states are distinct (pending, rejected, non-reached, reached-missing), a found plan
// renders its whole ordered change set with the wire's value semantics — `false`, `0`,
// nesting and an explicit `null` are VALUES, an omitted half is the unmeasured `—` and
// never reads as a change to null — and every absence is explicit: no hash, no roll-up,
// no steps, no phase is said, never dressed up as safety or a match. No decision control
// exists anywhere; the page says where decisions live. No IPC anywhere.
import { describe, expect, mock, test } from 'bun:test';
import { fireEvent, render, screen } from '@testing-library/react';
import type { ClusterReach } from '../../ipc/generated/ClusterReach';
import { H1_ACCESS_FIXTURES } from '../../ipc/generated/fixtures/h1-access';
import type { LiveRead } from '../../ipc/generated/LiveRead';
import type { MigrationPlanDetail } from '../../ipc/generated/MigrationPlanDetail';
import type { NamedPlan } from '../../ipc/generated/NamedPlan';
import type { UiError } from '../../ipc/generated/UiError';
import type { AccessActions } from '../access/AccessState';
import { PlanDetailScreen, type PlanDetailScreenProps, renderValue } from './PlanDetailScreen';

const pack = H1_ACCESS_FIXTURES;
const NOW = pack.at + 90_000;
const CONTACT = pack.at - 90_000;

const actions = (): AccessActions => ({
  retry: mock(),
  doctor: mock(),
  openTarget: mock(),
  toolchain: mock(),
  security: mock(),
});

/** A full 2.16b-shape detail: the whole ordered set, structured values, a hash. */
const FULL_DETAIL: MigrationPlanDetail = {
  namespace: 'shop',
  name: 'shop-1',
  created: '2026-10-16T09:00:00Z',
  phase: 'pending-approval',
  approvedAt: null,
  approvedBy: null,
  scope: {
    scopeType: 'application',
    application: { name: 'parser', namespace: 'default', environment: 'prod' },
    components: [],
    sourceCredential: null,
  },
  trigger: {
    triggerType: 'needs-removal',
    field: 'needs.pg',
    from: { tier: 'integrated', replicas: 2 },
    to: null,
    approvedSpecHash: 'sha256:abc123',
  },
  risks: {
    classification: 'data-migration',
    classifications: ['data-migration', 'requires-restart'],
    estimatedDowntime: '5-15 minutes',
    dataVolume: '12 GB',
    reversible: false,
    requiresFullBackup: true,
  },
  changes: [
    {
      changeType: 'needs-removal',
      field: 'needs.pg',
      classification: 'data-migration',
      severity: 3,
      from: { tier: 'integrated' },
      to: null,
    },
    {
      changeType: 'scale-to-zero',
      field: 'replicas',
      classification: 'requires-restart',
      severity: 1,
      from: 2,
      to: 0,
    },
    {
      changeType: 'env-reference-removal',
      field: 'env.DATABASE_URL',
      classification: 'security-boundary',
      severity: 4,
      from: 'secret: pg/uri',
      to: false,
    },
  ],
  planSteps: [
    { step: 1, action: 'Snapshot source DB to S3', estimatedDuration: '2m', reversible: true },
    { step: 2, action: 'Drop the claim', estimatedDuration: null, reversible: false },
  ],
  approvers: [],
};

const found = (detail: MigrationPlanDetail): NamedPlan => ({ plan: 'found', detail });

function readOf(report: NamedPlan | null, reach: ClusterReach = pack.reaches.reached) {
  const value: LiveRead<NamedPlan> = { reach, report, at: pack.at };
  return { status: 'ready', value } as const satisfies PlanDetailScreenProps['read'];
}

const baseProps = {
  target: 'prod-eu',
  namespace: 'shop',
  name: 'shop-1',
  lastContact: CONTACT,
  now: NOW,
  fetching: false,
  polling: true,
  lastReadAt: pack.at,
  refreshOpen: true,
  onBack: mock((): void => undefined),
} as const;

function renderDetail(
  read: PlanDetailScreenProps['read'],
  overrides: Partial<PlanDetailScreenProps> = {},
  acts: AccessActions = actions(),
) {
  return render(<PlanDetailScreen {...baseProps} {...overrides} actions={acts} read={read} />);
}

test('a found plan renders the whole ordered change set with the values’ own words', () => {
  renderDetail(readOf(found(FULL_DETAIL)));
  // The table holds every entry, in the recorded order — original order is the default.
  const table = screen.getByRole('table');
  const body = table.textContent ?? '';
  expect(body).toContain('needs-removal');
  expect(body).toContain('scale-to-zero');
  expect(body).toContain('env-reference-removal');
  expect(body.indexOf('needs-removal')).toBeLessThan(body.indexOf('scale-to-zero'));
  expect(body.indexOf('scale-to-zero')).toBeLessThan(body.indexOf('env-reference-removal'));
  // Each row's own words: the values are themselves — 2 → 0 as numbers, `false` as the
  // word, nesting as compact JSON — and the severities are the object's own ordinals.
  const rows = Array.from(table.querySelectorAll('tbody tr')).map((row) => row.textContent ?? '');
  expect(rows.length).toBe(3);
  expect(rows[0]).toContain('needs-removal');
  expect(rows[0]).toContain('{"tier":"integrated"}');
  expect(rows[0]).toContain('null');
  expect(rows[0]).toContain('3');
  expect(rows[1]).toContain('2');
  expect(rows[1]).toContain('0');
  expect(rows[1]).toContain('requires-restart');
  expect(rows[2]).toContain('secret: pg/uri');
  expect(rows[2]).toContain('false');
  expect(rows[2]).toContain('security-boundary');
  expect(rows[2]).toContain('4');
});

test('an explicit JSON null renders as null and an omitted half renders as — with its title', () => {
  // One change whose `from` the object does not carry, beside one whose `from` IS
  // explicit null: the same table must show the difference — `null` is a value, an
  // omitted property is the unmeasured marker with its own explanation, never null.
  const detail: MigrationPlanDetail = {
    ...FULL_DETAIL,
    // The omitted halves are OMITTED properties, not `undefined` values
    // (exactOptionalPropertyTypes): the object simply does not carry them.
    trigger: {
      triggerType: 'needs-removal',
      field: 'needs.pg',
      approvedSpecHash: null,
    },
    changes: [
      {
        changeType: 'trigger-clear',
        field: 'spec.trigger.from',
        classification: 'breaking',
        severity: 2,
        from: null,
        to: { nested: { flag: false } },
      },
      {
        changeType: 'add',
        field: 'env.NEW',
        classification: 'safe',
        severity: 0,
        to: 'value',
      },
    ],
  };
  renderDetail(readOf(found(detail)));
  // The trigger's omitted halves: the marker, each with the not-null explanation.
  const dashes = screen.getAllByText('—');
  expect(dashes.length).toBeGreaterThanOrEqual(2);
  for (const dash of dashes) {
    expect(dash.getAttribute('title')).toContain('not a change to null');
  }
  // The explicit null is the value `null`, never the marker.
  const table = screen.getByRole('table');
  const nulls = Array.from(table.querySelectorAll('code')).filter(
    (cell) => cell.textContent === 'null',
  );
  expect(nulls.length).toBe(1);
  expect(nulls[0]?.getAttribute('title') ?? null).toBeNull();
  // The nesting survived whole.
  expect(table.textContent).toContain('{"nested":{"flag":false}}');
});

test('renderValue keeps the wire distinction', () => {
  expect(renderValue(undefined)).toBe('—');
  expect(renderValue(null)).toBe('null');
  expect(renderValue(false)).toBe('false');
  expect(renderValue(0)).toBe('0');
  expect(renderValue('a string')).toBe('a string');
  expect(renderValue({ a: [1, false, null] })).toBe('{"a":[1,false,null]}');
});

test('the approval hash renders when present, and its absence is warned, never a match', () => {
  renderDetail(readOf(found(FULL_DETAIL)));
  expect(screen.getByText('sha256:abc123')).toBeTruthy();
  // A legacy plan with no hash: the explicit warning, never a silent absence.
  const legacy = {
    ...FULL_DETAIL,
    trigger: { ...FULL_DETAIL.trigger, approvedSpecHash: null },
  };
  renderDetail(readOf(found(legacy)));
  expect(screen.getByText(/No approvedSpecHash recorded/)).toBeTruthy();
  expect(screen.getByText(/NOT a match/)).toBeTruthy();
  // An EMPTY recorded hash is treated as no match, said as such.
  const empty = {
    ...FULL_DETAIL,
    trigger: { ...FULL_DETAIL.trigger, approvedSpecHash: '' },
  };
  renderDetail(readOf(found(empty)));
  expect(screen.getByText(/Recorded hash is empty/)).toBeTruthy();
});

test('legacy absences are explicit: no roll-up, no steps, no phase, no scope extras', () => {
  const bare: MigrationPlanDetail = {
    namespace: 'shop',
    name: 'legacy',
    created: '2026-10-16T09:00:00Z',
    phase: null,
    approvedAt: null,
    approvedBy: null,
    scope: { scopeType: 'app', application: null, components: [], sourceCredential: null },
    trigger: {
      triggerType: 'destructive-field',
      field: 'replicas',
      from: 1,
      to: 0,
      approvedSpecHash: null,
    },
    risks: {
      classification: null,
      classifications: [],
      estimatedDowntime: null,
      dataVolume: null,
      reversible: null,
      requiresFullBackup: null,
    },
    changes: [],
    planSteps: [],
    approvers: [],
  };
  renderDetail(readOf(found(bare)));
  // No phase recorded is said — never invented as pending or decided.
  expect(screen.getByText('none recorded yet — the plan is waiting')).toBeTruthy();
  // The empty roll-up and the empty change set each say their silence is not safety.
  expect(
    screen.getByText(/none recorded — the set's absence is not evidence of safety/),
  ).toBeTruthy();
  expect(
    screen.getByText(/No changes recorded — a legacy plan's silence is not evidence of safety/),
  ).toBeTruthy();
  expect(screen.getByText('No execution steps recorded.')).toBeTruthy();
  // Unrecorded booleans are the marker with its word, never "no".
  const section = screen.getByText('Risks').closest('section');
  if (section === null) throw new Error('the Risks section did not render');
  expect(section.textContent).toContain('— (not recorded)');
});

test('a vanished plan is its own reached state and no other plan is shown', () => {
  renderDetail(readOf({ plan: 'missing' }));
  expect(screen.getByText('No MigrationPlan at shop/shop-1')).toBeTruthy();
  expect(screen.getByText(/pruned the plan between the list and this page/)).toBeTruthy();
  expect(screen.queryByRole('table')).toBeNull();
  expect(screen.queryByText('Trigger')).toBeNull();
});

test('a non-reached cluster, a refusal and a pending read each keep their own state', () => {
  const failing = renderDetail(readOf(null, pack.reaches.failed));
  expect(failing.container.querySelector('table')).toBeNull();
  failing.unmount();
  const error: UiError = {
    code: 'apprafter::cluster::kube_failed',
    message: 'the cluster API request failed (forbidden): the migration plan',
    help: null,
    causes: [],
    fields: {},
  };
  const refused = renderDetail({ status: 'error', error });
  expect(refused.getByText(/forbidden/)).toBeTruthy();
  refused.unmount();
  const reading = renderDetail({ status: 'pending' }, { fetching: true });
  expect(reading.container.textContent).toContain('Reading the plan…');
  reading.unmount();
});

test('back returns to the list and no decision control exists anywhere', () => {
  const onBack = mock((): void => undefined);
  renderDetail(readOf(found(FULL_DETAIL)), { onBack });
  // The found detail's page carries exactly one back control: the header's.
  fireEvent.click(screen.getByText('Back to the list'));
  expect(onBack.mock.calls.length).toBe(1);
  // No decision CONTROL exists: no button carries a decision word anywhere on the page.
  const buttons = Array.from(document.body.querySelectorAll('button')).map(
    (button) => button.textContent ?? '',
  );
  for (const label of buttons) {
    expect(label).not.toMatch(/approve|reject/i);
  }
  // The page says where decisions live, and that it writes nothing.
  expect(screen.getByText(/Approve and reject stay with the CLI/)).toBeTruthy();
});

describe('scope facts', () => {
  test('platform components and credential refs render; the base environment reads as (base)', () => {
    const platform: MigrationPlanDetail = {
      ...FULL_DETAIL,
      scope: {
        scopeType: 'platform',
        application: null,
        components: ['pg', 'redis'],
        sourceCredential: null,
      },
    };
    renderDetail(readOf(found(platform)));
    const scope = screen.getByText('Scope').closest('section');
    if (scope === null) throw new Error('the Scope section did not render');
    expect(scope.textContent).toContain('pg');
    expect(scope.textContent).toContain('redis');
    const base: MigrationPlanDetail = {
      ...FULL_DETAIL,
      scope: {
        scopeType: 'application',
        application: { name: 'parser', namespace: 'default', environment: '' },
        components: [],
        sourceCredential: null,
      },
    };
    renderDetail(readOf(found(base)));
    expect(screen.getByText('(base)')).toBeTruthy();
  });
});
