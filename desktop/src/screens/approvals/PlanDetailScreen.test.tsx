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
import {
  APPLICATION_REJECT_RULE,
  PlanDetailScreen,
  type PlanDetailScreenProps,
  renderValue,
  SOURCECREDENTIAL_REJECT_RULE,
} from './PlanDetailScreen';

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
  // Absent phase renders cleanly as pending-approval (no misleading banner).
  expect(screen.getByText('pending-approval')).toBeTruthy();
  expect(screen.queryByText(/Status phase not yet recorded/)).toBeNull();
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
  // The page says where approve lives, that reject is refused for THIS plan's
  // application scope anywhere, and that it writes nothing (WI-1187).
  expect(screen.getByText(/Approve stays with the CLI/)).toBeTruthy();
  expect(screen.getByText(/cannot be rejected anywhere/)).toBeTruthy();
  // The stale generic wording — "Approve and reject stay with the CLI" — names a
  // reject the webhook would refuse here; it must not survive on this plan.
  expect(screen.queryByText(/Approve and reject stay with the CLI/)).toBeNull();
});

describe('Approve button wiring on interactive hosts (WI-1186)', () => {
  test('Approve… renders ONLY when onApprove is provided AND phase is pending-approval or unset', () => {
    const onApprove = mock();
    // 1. Literal pending-approval -> Approve… button is shown and invokes onApprove(detail).
    const pendingMount = renderDetail(readOf(found(FULL_DETAIL)), { onApprove });
    const btn = pendingMount.getByRole('button', { name: 'Approve…' });
    fireEvent.click(btn);
    expect(onApprove).toHaveBeenCalledTimes(1);
    expect(onApprove).toHaveBeenCalledWith(FULL_DETAIL);
    pendingMount.unmount();

    // 2. Null phase (no status recorded yet) -> still waiting, so Approve… is shown.
    const unrecorded: MigrationPlanDetail = { ...FULL_DETAIL, phase: null };
    const nullMount = renderDetail(readOf(found(unrecorded)), { onApprove });
    expect(nullMount.getByRole('button', { name: 'Approve…' })).toBeTruthy();
    nullMount.unmount();

    // 3. Decided phases -> hidden.
    for (const phase of ['approved', 'completed', 'executing', 'rejected']) {
      const decided: MigrationPlanDetail = { ...FULL_DETAIL, phase };
      const m = renderDetail(readOf(found(decided)), { onApprove });
      expect(m.queryByRole('button', { name: 'Approve…' })).toBeNull();
      m.unmount();
    }
  });

  test('interactive host preserves WI-1187 verbatim reject rules and hides Reject… for app, SourceCredential, and unnamed scopes — even in apprafter-system', () => {
    const onApprove = mock();
    const onReject = mock();
    const appInSystem: MigrationPlanDetail = {
      ...FULL_DETAIL,
      namespace: 'apprafter-system',
      name: 'app-in-system',
    };
    const appMount = renderDetail(readOf(found(appInSystem)), { onApprove, onReject });
    expect(appMount.getByRole('button', { name: 'Approve…' })).toBeTruthy();
    expect(appMount.queryByRole('button', { name: 'Reject…' }) === null).toBe(true);
    expect(appMount.getByText(APPLICATION_REJECT_RULE)).toBeTruthy();
    expect(appMount.getByText(/Pending plans can be approved here/)).toBeTruthy();
    appMount.unmount();

    const credMount = renderDetail(
      readOf(
        found({
          ...FULL_DETAIL,
          namespace: 'apprafter-system',
          scope: {
            scopeType: 'sourcecredential',
            application: null,
            components: [],
            sourceCredential: { name: 'upstream', namespace: 'apprafter-system' },
          },
        }),
      ),
      { onApprove, onReject },
    );
    expect(credMount.queryByRole('button', { name: 'Reject…' }) === null).toBe(true);
    expect(credMount.getByText(SOURCECREDENTIAL_REJECT_RULE)).toBeTruthy();
    credMount.unmount();

    const unnamedMount = renderDetail(
      readOf(
        found({
          ...FULL_DETAIL,
          namespace: 'apprafter-system',
          scope: {
            scopeType: null,
            application: null,
            components: [],
            sourceCredential: null,
          },
        }),
      ),
      { onApprove, onReject },
    );
    expect(unnamedMount.queryByRole('button', { name: 'Reject…' }) === null).toBe(true);
    unnamedMount.unmount();
  });

  test('Reject… renders ONLY when onReject is provided, phase is pending-approval, AND spec.scope.type is platform (WI-1182)', () => {
    const onApprove = mock();
    const onReject = mock();
    const platformPending: MigrationPlanDetail = {
      ...FULL_DETAIL,
      namespace: 'apprafter-system',
      name: 'platform-bump',
      scope: {
        scopeType: 'platform',
        application: null,
        components: ['cilium', 'cert-manager'],
        sourceCredential: null,
      },
    };
    const pendingMount = renderDetail(readOf(found(platformPending)), { onApprove, onReject });
    const rejectBtn = pendingMount.getByRole('button', { name: 'Reject…' });
    fireEvent.click(rejectBtn);
    expect(onReject).toHaveBeenCalledTimes(1);
    expect(onReject).toHaveBeenCalledWith(platformPending);
    expect(
      pendingMount.getByText(
        /Pending platform plans can be approved or rejected here with an OS confirmation/,
      ),
    ).toBeTruthy();
    pendingMount.unmount();

    const nullPhase = renderDetail(readOf(found({ ...platformPending, phase: null })), {
      onApprove,
      onReject,
    });
    expect(nullPhase.getByRole('button', { name: 'Reject…' })).toBeTruthy();
    nullPhase.unmount();

    for (const phase of ['approved', 'rejected', 'completed']) {
      const m = renderDetail(readOf(found({ ...platformPending, phase })), { onApprove, onReject });
      expect(m.queryByRole('button', { name: 'Reject…' }) === null).toBe(true);
      m.unmount();
    }

    const readOnly = renderDetail(readOf(found(platformPending)));
    expect(readOnly.queryByRole('button', { name: 'Reject…' }) === null).toBe(true);
    readOnly.unmount();
  });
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

describe('the scope’s own reject rule, quoted verbatim (WI-1187)', () => {
  // The admission webhook's own sentences, copied independently from
  // operator/admission-webhook/src/validator_migrationplan.rs:345–355 (the Rust
  // `\`-continuations join with single spaces). The page must render THESE, exactly.
  const WEBHOOK_APPLICATION_RULE =
    'application-scope MigrationPlans cannot be rejected; revert the Git commit in your application repo and let the Application reconciler supersede this plan (ADR 0027)';
  const WEBHOOK_SOURCECREDENTIAL_RULE =
    'sourcecredential-scope MigrationPlans cannot be rejected; re-widen the SourceCredential coverage in your spec and let the SourceCredential reconciler supersede this plan (ADR 0039). sourcecredential-scope plans are approve-only';

  const withScope = (
    scope: MigrationPlanDetail['scope'],
    overrides: Partial<MigrationPlanDetail> = {},
  ): MigrationPlanDetail => ({ ...FULL_DETAIL, scope, ...overrides });

  function noRejectControl(): void {
    const buttons = Array.from(document.body.querySelectorAll('button')).map(
      (button) => button.textContent ?? '',
    );
    for (const label of buttons) expect(label).not.toMatch(/approve|reject/i);
  }

  /** The page's read-only footer note — the one note that ends "here writes." */
  function footer(): HTMLElement {
    return screen.getByText(/here writes\.\s*$/i);
  }

  test('an application-scope plan shows its rule verbatim and the repo/reconciler alternative', () => {
    renderDetail(readOf(found(FULL_DETAIL)));
    // The webhook's exact sentence, character for character — and never the other
    // scope's rule.
    expect(screen.getByText(WEBHOOK_APPLICATION_RULE)).toBeTruthy();
    expect(screen.queryByText(WEBHOOK_SOURCECREDENTIAL_RULE)).toBeNull();
    const guidance = screen.getByText(/Reject is refused for application scope/).closest('section');
    if (guidance === null) throw new Error('the application guidance did not render');
    // The alternative is the plan's own application — named from the object, never an
    // invented repo path or commit.
    expect(guidance.textContent).toContain('revert the reviewed change');
    expect(guidance.textContent).toContain('Application reconciler supersedes');
    expect(guidance.textContent).toContain('parser');
    // The quote is said to be guidance: this page sent nothing, so no server answer
    // is claimed.
    expect(guidance.textContent).toContain('guidance for you, not an answer this page received');
    expect(guidance.textContent).toContain('nothing was sent');
    // The footer: approve only — the generic "approve and reject stay with the CLI"
    // wording must not promise a reject the webhook refuses everywhere.
    expect(footer().textContent).toContain('Approve stays with the CLI');
    expect(footer().textContent).toContain('cannot be rejected anywhere');
    expect(footer().textContent).not.toContain('Approve and reject stay with the CLI');
    noRejectControl();
  });

  test('a SourceCredential-scope plan quotes its own distinct rule, not a Git revert', () => {
    const credential: MigrationPlanDetail = withScope({
      scopeType: 'sourcecredential',
      application: null,
      components: [],
      sourceCredential: { name: 'upstream-mirror', namespace: 'apprafter-system' },
    });
    renderDetail(readOf(found(credential)));
    expect(screen.getByText(WEBHOOK_SOURCECREDENTIAL_RULE)).toBeTruthy();
    // NOT the application rule: this scope is not an app, and its alternative is
    // re-widening the coverage, not a Git revert.
    expect(screen.queryByText(WEBHOOK_APPLICATION_RULE)).toBeNull();
    const guidance = screen
      .getByText(/Reject is refused for SourceCredential scope/)
      .closest('section');
    if (guidance === null) throw new Error('the SourceCredential guidance did not render');
    expect(guidance.textContent).toContain('not an application plan');
    expect(guidance.textContent).toContain('not a Git revert');
    expect(guidance.textContent).toContain('re-widen');
    expect(guidance.textContent).toContain('SourceCredential reconciler supersedes');
    expect(guidance.textContent).toContain('upstream-mirror');
    expect(guidance.textContent).not.toContain('revert the reviewed change');
    // Approve-only is the rule's own word; the footer repeats it and never the
    // generic "approve and reject" wording.
    expect(footer().textContent).toContain('approve-only');
    expect(footer().textContent).not.toContain('Approve and reject stay with the CLI');
    noRejectControl();
  });

  test('a pending platform plan is never claimed approve-only; its guidance stays accurate', () => {
    const platform: MigrationPlanDetail = withScope({
      scopeType: 'platform',
      application: null,
      components: ['pg'],
      sourceCredential: null,
    });
    renderDetail(readOf(found(platform)));
    // No scope-specific webhook quote is shown for platform: neither scope's rule.
    expect(screen.queryByText(WEBHOOK_APPLICATION_RULE)).toBeNull();
    expect(screen.queryByText(WEBHOOK_SOURCECREDENTIAL_RULE)).toBeNull();
    expect(screen.queryByText(/approve-only/)).toBeNull();
    // The accurate platform words: approve AND reject both stay with the CLI.
    expect(footer().textContent).toContain('Approve and reject stay with the CLI');
    const guidance = screen.getByText(/Rejection for a platform-scope plan/).closest('section');
    if (guidance === null) throw new Error('the platform guidance did not render');
    expect(guidance.textContent).toContain('reject is not refused for platform scope');
    noRejectControl();
  });

  test('platform plan with absent phase enables Approve and Reject, shows upgrade and rollback pin, omits legacy hash warnings, and formats Created', () => {
    const onApprove = mock((): void => undefined);
    const onReject = mock((): void => undefined);
    const platform: MigrationPlanDetail = {
      namespace: 'apprafter-system',
      name: 'platform-0-2-84-to-0-2-85',
      created: '2026-12-28T11:18:00Z',
      phase: null,
      approvedAt: null,
      approvedBy: null,
      scope: {
        scopeType: 'platform',
        application: null,
        components: ['platform-stack'],
        sourceCredential: null,
      },
      trigger: {
        triggerType: 'platform-classification',
        field: 'spec.pin',
        from: '0.2.84',
        to: '0.2.85',
        approvedSpecHash: null,
      },
      risks: {
        classification: 'requires-restart',
        classifications: [],
        estimatedDowntime: null,
        dataVolume: null,
        reversible: null,
        requiresFullBackup: null,
      },
      changes: [],
      planSteps: [],
      approvers: [],
      previousSpecSnapshot: { pin: null },
    };
    const { container } = renderDetail(readOf(found(platform)), {
      namespace: 'apprafter-system',
      name: 'platform-0-2-84-to-0-2-85',
      onApprove,
      onReject,
    });
    expect(screen.getByRole('button', { name: 'Approve…' })).toBeTruthy();
    expect(screen.getByRole('button', { name: 'Reject…' })).toBeTruthy();
    expect(screen.queryByText(/Status phase not yet recorded/)).toBeNull();
    expect(screen.queryByText(/Missing approvedSpecHash/)).toBeNull();
    expect(screen.queryByText(/legacy plan's silence/)).toBeNull();
    expect(screen.getByText('0.2.84 → 0.2.85')).toBeTruthy();
    expect(
      screen.getByText(
        /keeps PlatformStack unpinned and holds the cluster at 0\.2\.84 \(skips 0\.2\.85 while this rejected plan exists\)/,
      ),
    ).toBeTruthy();
    expect(screen.getByText(/Platform-scope plans anchor rollback/)).toBeTruthy();
    expect(
      screen.getByText(/No per-component change rows were recorded on this plan/),
    ).toBeTruthy();
    expect(
      screen.getByText(/Approving updates the platform-stack Argo CD targetRevision to 0\.2\.85/),
    ).toBeTruthy();
    // Created displays formatted local timestamp with full UTC ISO in title and wraps cleanly.
    const createdCell = container.querySelector('[title*="UTC: 2026-12-28T11:18:00Z"]');
    expect(createdCell).not.toBeNull();
    expect(createdCell?.getAttribute('data-wrap')).toBe('true');
    expect(createdCell?.textContent).not.toBe('2026-12-28T11:18:00Z');
  });

  test('platform plan with populated changes and steps renders all rows and steps', () => {
    const rich: MigrationPlanDetail = {
      namespace: 'apprafter-system',
      name: 'platform-0-2-84-to-0-2-85',
      created: '2026-12-28T11:18:00Z',
      phase: 'pending-approval',
      approvedAt: null,
      approvedBy: null,
      scope: {
        scopeType: 'platform',
        application: null,
        components: ['platform-stack'],
        sourceCredential: null,
      },
      trigger: {
        triggerType: 'platform-classification',
        field: 'spec.pin',
        from: '0.2.84',
        to: '0.2.85',
        approvedSpecHash: null,
      },
      risks: {
        classification: 'requires-restart',
        classifications: ['requires-restart'],
        estimatedDowntime: null,
        dataVolume: null,
        reversible: null,
        requiresFullBackup: false,
      },
      changes: [
        {
          changeType: 'platform-stack-upgrade',
          field: 'spec.pin',
          classification: 'requires-restart',
          severity: 1,
          from: '0.2.84',
          to: '0.2.85',
        },
        {
          changeType: 'operator-upgrade',
          field: 'components.apprafter-operator',
          classification: 'requires-restart',
          severity: 1,
          from: 'v0.2.56',
          to: 'v0.2.57',
        },
      ],
      planSteps: [
        {
          step: 1,
          action:
            'platform-stack 0.2.85 (operator v0.2.57): Bumps cnpg and dragonfly. [refs: WI-376]',
          estimatedDuration: null,
          reversible: true,
        },
      ],
      approvers: [],
      previousSpecSnapshot: { pin: '0.2.84' },
    };
    renderDetail(readOf(found(rich)), {
      namespace: 'apprafter-system',
      name: 'platform-0-2-84-to-0-2-85',
    });
    expect(screen.getByText('operator-upgrade')).toBeTruthy();
    expect(screen.getByText('components.apprafter-operator')).toBeTruthy();
    expect(screen.getByText(/Bumps cnpg and dragonfly/)).toBeTruthy();
    expect(
      screen.getByText(/restores PlatformStack spec\.pin to 0\.2\.84 and cancels this upgrade/),
    ).toBeTruthy();
    expect(screen.getAllByText('0.2.84').length).toBeGreaterThanOrEqual(2);
  });

  test('an unnamed or unknown scope shows no scope rule and no reject action', () => {
    for (const scopeType of [null, 'mystery']) {
      const unnamed: MigrationPlanDetail = withScope({
        scopeType,
        application: null,
        components: [],
        sourceCredential: null,
      });
      const mounted = renderDetail(readOf(found(unnamed)));
      expect(screen.queryByText(WEBHOOK_APPLICATION_RULE)).toBeNull();
      expect(screen.queryByText(WEBHOOK_SOURCECREDENTIAL_RULE)).toBeNull();
      expect(screen.queryByText(/what to do instead/)).toBeNull();
      // The honest words: the scope is not named, and nothing offers a reject.
      expect(screen.getByText(/does not name/)).toBeTruthy();
      expect(footer().textContent).toContain('Approve stays with the CLI');
      expect(footer().textContent).not.toContain('Approve and reject stay with the CLI');
      noRejectControl();
      mounted.unmount();
    }
  });

  test('a decided plan gets no actionable alternative — pending vs terminal is kept apart', () => {
    for (const phase of ['completed', 'failed', 'approved', 'executing']) {
      const decided: MigrationPlanDetail = { ...FULL_DETAIL, phase };
      const mounted = renderDetail(readOf(found(decided)));
      // The application rule and the revert lead are NOT shown as if the plan were
      // still waiting for someone to act on it.
      expect(screen.queryByText(WEBHOOK_APPLICATION_RULE)).toBeNull();
      expect(screen.queryByText(/revert the reviewed change/)).toBeNull();
      expect(screen.getByText('This plan is decided')).toBeTruthy();
      expect(screen.getByText(/no revert-instead-of-reject step is offered/)).toBeTruthy();
      expect(footer().textContent).toContain('no rejection decision is open');
      noRejectControl();
      mounted.unmount();
    }
  });

  test('scope identity is spec.scope.type, never the namespace, and names may coincide', () => {
    // A plan INSIDE apprafter-system whose scope is application: application words,
    // not platform words — the namespace decides nothing.
    const insideSystem: MigrationPlanDetail = {
      ...FULL_DETAIL,
      namespace: 'apprafter-system',
      name: 'parser',
    };
    let mounted = renderDetail(readOf(found(insideSystem)));
    expect(screen.getByText(WEBHOOK_APPLICATION_RULE)).toBeTruthy();
    expect(screen.queryByText(WEBHOOK_SOURCECREDENTIAL_RULE)).toBeNull();
    mounted.unmount();
    // The equal name at another address, sourcecredential scope: its own rule.
    const named: MigrationPlanDetail = withScope({
      scopeType: 'sourcecredential',
      application: null,
      components: [],
      sourceCredential: { name: 'upstream-mirror', namespace: 'shop' },
    });
    mounted = renderDetail(readOf(found(named)));
    expect(screen.getByText(WEBHOOK_SOURCECREDENTIAL_RULE)).toBeTruthy();
    expect(screen.queryByText(WEBHOOK_APPLICATION_RULE)).toBeNull();
    mounted.unmount();
    // An application-scope plan whose application ref the object does not carry:
    // still application words, and no invented application.
    const bare: MigrationPlanDetail = withScope({
      scopeType: 'application',
      application: null,
      components: [],
      sourceCredential: null,
    });
    mounted = renderDetail(readOf(found(bare)));
    expect(screen.getByText(WEBHOOK_APPLICATION_RULE)).toBeTruthy();
    mounted.unmount();
  });

  test('no status written yet is still a waiting plan: the rule shows, not a decided note, and Approve is enabled when wired', () => {
    const onApprove = mock((): void => undefined);
    const waiting: MigrationPlanDetail = { ...FULL_DETAIL, phase: null };
    renderDetail(readOf(found(waiting)), { onApprove });
    expect(screen.getByText(WEBHOOK_APPLICATION_RULE)).toBeTruthy();
    expect(screen.queryByText(/Status phase not yet recorded/)).toBeNull();
    expect(screen.getByRole('button', { name: 'Approve…' })).toBeTruthy();
    expect(screen.getByText(/This plan waits for a decision/)).toBeTruthy();
    expect(screen.queryByText(/This plan is decided/)).toBeNull();
  });
});
