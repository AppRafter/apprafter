// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Mounted tests for MigrationApproveFlow (D.7, WI-1186): full native-held review before
// OS confirmation, legacy/empty hash warnings, drift detection without auto-execution,
// cancel/lock discard, prepare refusals, all execute outcomes including unknown readback
// without retry, and Check status read-only refresh.
import { afterEach, beforeEach, expect, mock, test } from 'bun:test';
import { Channel } from '@tauri-apps/api/core';
import { clearMocks } from '@tauri-apps/api/mocks';
import { cleanup, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import type { ReactNode } from 'react';
import * as api from '../../ipc/api';
import type { AppInfo } from '../../ipc/generated/AppInfo';
import { CORE_ERROR_CODES } from '../../ipc/generated/core-errors';
import { DESKTOP_ERROR_CODES } from '../../ipc/generated/errors';
import type { MigrationApproveForm } from '../../ipc/generated/MigrationApproveForm';
import type { MigrationPlanDetail } from '../../ipc/generated/MigrationPlanDetail';
import type { JsonValue } from '../../ipc/generated/serde_json/JsonValue';
import { resetHeldPlans } from '../../ipc/heldPlans';
import { resetLifecycle, sessionLocked } from '../../ipc/lifecycle';
import { installMockIpc, MOCK_PASSWORD, mockOps } from '../../ipc/mock';
import { resetOperations } from '../../ipc/operations';
import { renderScreen } from '../../test/screens';
import { settleIpc } from '../../test/settle';
import { MigrationApproveFlow, outcomeOf } from './MigrationApproveFlow';

beforeEach(async () => {
  installMockIpc({ opDelayMs: 0 });
  await api.unlock();
});

afterEach(async () => {
  cleanup();
  await settleIpc();
  resetOperations();
  resetHeldPlans();
  resetLifecycle();
  clearMocks();
});

const DETAIL: MigrationPlanDetail = {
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
    from: { tier: 'integrated' },
    to: null,
    approvedSpecHash: 'sha256:abc123',
  },
  risks: {
    classification: 'data-migration',
    classifications: ['data-migration', 'requires-restart'],
    estimatedDowntime: null,
    dataVolume: null,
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
    {
      changeType: 'env-add',
      field: 'env.NEW',
      classification: 'safe',
      severity: 0,
      to: 'claim.pg.uri',
    },
  ],
  planSteps: [
    { step: 1, action: 'Snapshot source DB to S3', estimatedDuration: '2m', reversible: true },
    { step: 2, action: 'Drop the claim', estimatedDuration: null, reversible: false },
  ],
  approvers: [],
};

const heldApprovePlan = (result: JsonValue, gesture: 'os' | 'store_secret' = 'os') =>
  mockOps().registerPlan(
    {
      class: 'bounded',
      title: "Approve migration plan 'shop-1' in 'shop'",
      target: 'prod-eu',
      changes: [
        {
          kind: 'MigrationPlan',
          object: 'shop-1',
          action: 'update',
          detail: 'Writes status.phase = approved on this reviewed MigrationPlan.',
        },
      ],
    },
    { end: () => ({ result }) },
    gesture,
  );

const prepareOf = (
  end: () => { result: JsonValue },
): ((form: MigrationApproveForm) => Promise<number>) =>
  mock(
    (): Promise<number> =>
      Promise.resolve(mockOps().startRead('Approve migration plan · shop-1', 'prod-eu', { end })),
  );

function renderFlow(
  over: {
    readonly target?: string;
    readonly namespace?: string;
    readonly name?: string;
    readonly viewedDetail?: MigrationPlanDetail;
    readonly prepare?: ((form: MigrationApproveForm) => Promise<number>) | undefined;
    readonly onRan?: () => void;
    readonly info?: AppInfo;
  } = {},
) {
  const onCheckStatus = mock();
  const onClose = mock();
  const node: ReactNode = (
    <MigrationApproveFlow
      target={over.target ?? 'prod-eu'}
      namespace={over.namespace ?? 'shop'}
      name={over.name ?? 'shop-1'}
      viewedDetail={over.viewedDetail ?? DETAIL}
      onRan={over.onRan}
      onCheckStatus={onCheckStatus}
      onClose={onClose}
      prepare={over.prepare}
    />
  );
  return {
    ...renderScreen(node, over.info === undefined ? undefined : { info: over.info }),
    onCheckStatus,
    onClose,
  };
}

const REVIEW_DIALOG = "Approve migration plan 'shop-1' in 'shop'";

test('happy path: prepares, shows full ordered review with null vs — and hash, confirms via OS gesture, shows recorded receipt (not execution), and Check status refreshes', async () => {
  const user = userEvent.setup();
  const onRan = mock();
  const { onCheckStatus, onClose } = renderFlow({ onRan });
  const dialog = await screen.findByRole('dialog', { name: REVIEW_DIALOG });
  expect(within(dialog).getByText("Approve migration plan 'shop-1' in 'shop'")).toBeTruthy();
  expect(within(dialog).getByText('sha256:abc123')).toBeTruthy();
  expect(within(dialog).getByText(/Snapshot source DB to S3/)).toBeTruthy();
  expect(within(dialog).queryByText(/This plan changed since you opened it/) === null).toBe(true);
  const table = within(dialog).getByRole('table', { name: 'Detected changes' });
  expect(table.textContent).toContain('needs-removal');
  expect(table.textContent).toContain('null');
  expect(table.textContent).toContain('—');

  await user.click(within(dialog).getByRole('button', { name: 'Approve plan' }));

  const receipts = await screen.findAllByText(/status\.phase = approved accepted by the apiserver/);
  expect(receipts.length).toBeGreaterThanOrEqual(1);
  expect(
    screen.getAllByText(/Controller execution of the planned changes happens afterwards/).length,
  ).toBeGreaterThanOrEqual(1);
  expect(onRan).toHaveBeenCalledTimes(1);

  await user.click(screen.getByRole('button', { name: 'Check status' }));
  expect(onCheckStatus).toHaveBeenCalledTimes(1);
  expect(onClose).toHaveBeenCalledTimes(1);
});

test('shows legacy/empty approvedSpecHash warnings inside the confirmation review', async () => {
  for (const hash of [null, '']) {
    const legacyDetail: MigrationPlanDetail = {
      ...DETAIL,
      trigger: { ...DETAIL.trigger, approvedSpecHash: hash },
    };
    const prepare = prepareOf(() => ({
      result: {
        prepare: 'ready',
        detail: legacyDetail,
        plan: heldApprovePlan({
          approve: 'patched',
          target: 'prod-eu',
          namespace: 'shop',
          name: 'shop-1',
          approval: { approval: 'recorded' },
        }),
      } as unknown as JsonValue,
    }));
    const { onClose } = renderFlow({ viewedDetail: legacyDetail, prepare });
    const dialog = await screen.findByRole('dialog', { name: REVIEW_DIALOG });
    if (hash === null) {
      expect(within(dialog).getByText(/Missing approvedSpecHash/)).toBeTruthy();
    } else {
      expect(within(dialog).getByText(/Empty approvedSpecHash/)).toBeTruthy();
    }
    expect(onClose).not.toHaveBeenCalled();
    cleanup();
    resetOperations();
    resetHeldPlans();
  }
});

test('platform review modal omits Missing approvedSpecHash and shows rollback pin snapshot', async () => {
  const platDetail: MigrationPlanDetail = {
    ...DETAIL,
    namespace: 'apprafter-system',
    name: 'platform-0-2-84-to-0-2-85',
    phase: null,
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
    changes: [],
    planSteps: [],
    previousSpecSnapshot: { pin: null },
  };
  const prepare = prepareOf(() => ({
    result: {
      prepare: 'ready',
      detail: platDetail,
      plan: heldApprovePlan({
        approve: 'patched',
        target: 'prod-eu',
        namespace: 'apprafter-system',
        name: 'platform-0-2-84-to-0-2-85',
        approval: { approval: 'recorded' },
      }),
    } as unknown as JsonValue,
  }));
  renderFlow({ viewedDetail: platDetail, prepare });
  const dialog = await screen.findByRole('dialog', { name: REVIEW_DIALOG });
  expect(within(dialog).queryByText(/Missing approvedSpecHash/)).toBeNull();
  expect(within(dialog).getByText('pending-approval')).toBeTruthy();
  expect(within(dialog).getByText('unpinned (channel-following)')).toBeTruthy();
});

test('when the held snapshot drifted from viewedDetail, warns explicitly and never auto-executes', async () => {
  const heldDetail: MigrationPlanDetail = {
    ...DETAIL,
    changes: [
      ...DETAIL.changes,
      {
        changeType: 'port-change',
        field: 'expose.port',
        classification: 'breaking',
        severity: 4,
        from: 80,
        to: 8443,
      },
    ],
  };
  let executeCalls = 0;
  const plan = mockOps().registerPlan(
    {
      class: 'bounded',
      title: "Approve migration plan 'shop-1' in 'shop'",
      target: 'prod-eu',
      changes: [{ kind: 'MigrationPlan', object: 'shop-1', action: 'update', detail: 'patch' }],
    },
    {
      end: () => {
        executeCalls += 1;
        return {
          result: {
            approve: 'patched',
            target: 'prod-eu',
            namespace: 'shop',
            name: 'shop-1',
            approval: { approval: 'recorded' },
          },
        };
      },
    },
    'os',
  );
  const prepare = prepareOf(() => ({
    result: { prepare: 'ready', detail: heldDetail, plan } as unknown as JsonValue,
  }));
  renderFlow({ prepare });
  const dialog = await screen.findByRole('dialog', { name: REVIEW_DIALOG });
  expect(within(dialog).getByText('This plan changed since you opened it')).toBeTruthy();
  expect(within(dialog).getByText('port-change')).toBeTruthy();
  await settleIpc();
  expect(executeCalls).toBe(0);
});

test('cancelling the review discards the held plan with zero writes', async () => {
  const user = userEvent.setup();
  const plan = heldApprovePlan({
    approve: 'patched',
    target: 'prod-eu',
    namespace: 'shop',
    name: 'shop-1',
    approval: { approval: 'recorded' },
  });
  const prepare = prepareOf(() => ({
    result: { prepare: 'ready', detail: DETAIL, plan } as unknown as JsonValue,
  }));
  const { onClose } = renderFlow({ prepare });
  const dialog = await screen.findByRole('dialog', { name: REVIEW_DIALOG });
  await user.click(within(dialog).getByRole('button', { name: 'Cancel' }));
  expect(onClose).toHaveBeenCalledTimes(1);
  await waitFor(async () => {
    const ops = await api.opList();
    expect(ops).toEqual([]);
  });
});

test('a non-OS gesture plan fails closed without executing', async () => {
  const plan = heldApprovePlan(
    {
      approve: 'patched',
      target: 'prod-eu',
      namespace: 'shop',
      name: 'shop-1',
      approval: { approval: 'recorded' },
    },
    'store_secret',
  );
  const prepare = prepareOf(() => ({
    result: { prepare: 'ready', detail: DETAIL, plan } as unknown as JsonValue,
  }));
  renderFlow({ prepare });
  expect(await screen.findByText(/did not match target prod-eu and OS confirmation/)).toBeTruthy();
});

test('prepare refusals (missing, not_pending with/without observed, unholdable_identity) hold no plan', async () => {
  for (const [why, expected] of [
    [{ why: 'missing', namespace: 'shop', name: 'shop-1' }, /No MigrationPlan found/],
    [
      { why: 'not_pending', namespace: 'shop', name: 'shop-1', observed: 'approved' },
      /is in phase “approved”/,
    ],
    [{ why: 'not_pending', namespace: 'shop', name: 'shop-1' }, /records no status phase yet/],
    [
      { why: 'unholdable_identity', namespace: 'shop', name: 'shop-1' },
      /lacks a holdable cluster identity/,
    ],
  ] as const) {
    const prepare = prepareOf(() => ({
      result: { prepare: 'refused', why } as unknown as JsonValue,
    }));
    renderFlow({ prepare });
    expect(await screen.findByText(expected)).toBeTruthy();
    expect(await api.opList()).toEqual([]);
    cleanup();
    resetOperations();
    resetHeldPlans();
  }
});

test('execute outcomes surface conflict, refused, unknown with/without observedPhase, not_attempted, no_longer_as_reviewed, wrong_target, and unreadable JSON honestly', async () => {
  const user = userEvent.setup();
  const cases: readonly [JsonValue, RegExp][] = [
    [
      {
        approve: 'patched',
        target: 'prod-eu',
        namespace: 'shop',
        name: 'shop-1',
        approval: { approval: 'conflict' },
      },
      /conflict \(409\)/,
    ],
    [
      {
        approve: 'patched',
        target: 'prod-eu',
        namespace: 'shop',
        name: 'shop-1',
        approval: { approval: 'refused', kind: 'forbidden' },
      },
      /denied \(forbidden\)/,
    ],
    [
      {
        approve: 'patched',
        target: 'prod-eu',
        namespace: 'shop',
        name: 'shop-1',
        approval: { approval: 'unknown', observedPhase: 'approved' },
      },
      /single follow-up readback observed phase “approved”/,
    ],
    [
      {
        approve: 'patched',
        target: 'prod-eu',
        namespace: 'shop',
        name: 'shop-1',
        approval: { approval: 'unknown' },
      },
      /could not confirm its phase/,
    ],
    [
      {
        approve: 'patched',
        target: 'prod-eu',
        namespace: 'shop',
        name: 'shop-1',
        approval: { approval: 'not_attempted' },
      },
      /never sent/,
    ],
    [
      {
        approve: 'refused',
        why: { refused: 'no_longer_as_reviewed', namespace: 'shop', name: 'shop-1' },
      },
      /changed between review and confirmation/,
    ],
    [
      {
        approve: 'refused',
        why: { refused: 'wrong_target', expected: 'staging', carried: 'prod-eu' },
      },
      /changed from “prod-eu” to “staging”/,
    ],
    [{ unexpected: true }, /did not match the expected receipt shape/],
  ];

  for (const [payload, expected] of cases) {
    const plan = heldApprovePlan(payload);
    const prepare = prepareOf(() => ({
      result: { prepare: 'ready', detail: DETAIL, plan } as unknown as JsonValue,
    }));
    renderFlow({ prepare });
    const dialog = await screen.findByRole('dialog', { name: REVIEW_DIALOG });
    await user.click(within(dialog).getByRole('button', { name: 'Approve plan' }));
    expect((await screen.findAllByText(expected)).length).toBeGreaterThanOrEqual(1);
    cleanup();
    resetOperations();
    resetHeldPlans();
  }
});

test('OS auth denial keeps the review open so no write occurs', async () => {
  const user = userEvent.setup();
  installMockIpc({ opDelayMs: 0, auth: 'pam' });
  await api.unlockWithPassword(MOCK_PASSWORD);
  const info = await api.appInfo();
  renderFlow({ info });
  const dialog = await screen.findByRole('dialog', { name: REVIEW_DIALOG });
  const pwField = within(dialog).getByLabelText('System password');
  await user.type(pwField, 'wrong-password');
  await user.click(within(dialog).getByRole('button', { name: 'Approve plan' }));
  expect(
    await within(dialog).findByText(/That password is not right|Authentication failure/i),
  ).toBeTruthy();
  expect(screen.queryByText(/status\.phase = approved accepted/) === null).toBe(true);
});

test('locking while open discards the held review plan cleanly', async () => {
  const plan = heldApprovePlan({
    approve: 'patched',
    target: 'prod-eu',
    namespace: 'shop',
    name: 'shop-1',
    approval: { approval: 'recorded' },
  });
  const prepare = prepareOf(() => ({
    result: { prepare: 'ready', detail: DETAIL, plan } as unknown as JsonValue,
  }));
  renderFlow({ prepare });
  await screen.findByRole('dialog', { name: REVIEW_DIALOG });
  await api.lockNow();
  sessionLocked();
  await settleIpc();
  await api.unlock();
  const err = await api.opExecute(plan.opId, new Channel()).catch((e: unknown) => e);
  expect((err as api.IpcError).error.code).toBe(DESKTOP_ERROR_CODES.PLAN_NOT_FOUND);
});

test('outcomeOf validates shapes and rejects malformed payloads without casting', () => {
  expect(outcomeOf(null)).toEqual({ approve: 'unreadable' });
  expect(outcomeOf({ approve: 'patched', namespace: 'shop', name: 'shop-1' })).toEqual({
    approve: 'unreadable',
  });
  expect(
    outcomeOf({
      approve: 'patched',
      namespace: 'shop',
      name: 'shop-1',
      approval: { approval: 'unknown', observedPhase: 123 },
    }),
  ).toEqual({ approve: 'unreadable' });
  expect(
    outcomeOf({
      approve: 'patched',
      target: 'prod-eu',
      namespace: 'shop',
      name: 'shop-1',
      approval: { approval: 'recorded' },
    }),
  ).toEqual({
    approve: 'patched',
    target: 'prod-eu',
    namespace: 'shop',
    name: 'shop-1',
    approval: { approval: 'recorded' },
  });
  expect(CORE_ERROR_CODES.OP_CANCELLED).toBeDefined();
});
