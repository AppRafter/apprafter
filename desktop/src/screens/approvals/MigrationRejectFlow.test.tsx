// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Mounted tests for MigrationRejectFlow (D.7, WI-1182): platform-only native review
// before OS confirmation, non-platform scope refusals citing verbatim ADR 0027/0039 rules,
// drift detection without auto-execution, cancel/lock discard, execute outcomes including
// 403 webhook denial and unknown readback without retry, and PAM denial keeping review open.
import { afterEach, beforeEach, expect, mock, test } from 'bun:test';
import { Channel } from '@tauri-apps/api/core';
import { clearMocks } from '@tauri-apps/api/mocks';
import { cleanup, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import type { ReactNode } from 'react';
import * as api from '../../ipc/api';
import type { AppInfo } from '../../ipc/generated/AppInfo';
import { DESKTOP_ERROR_CODES } from '../../ipc/generated/errors';
import type { MigrationPlanDetail } from '../../ipc/generated/MigrationPlanDetail';
import type { MigrationRejectForm } from '../../ipc/generated/MigrationRejectForm';
import type { JsonValue } from '../../ipc/generated/serde_json/JsonValue';
import { resetHeldPlans } from '../../ipc/heldPlans';
import { resetLifecycle, sessionLocked } from '../../ipc/lifecycle';
import { installMockIpc, MOCK_PASSWORD, mockOps } from '../../ipc/mock';
import { resetOperations } from '../../ipc/operations';
import { renderScreen } from '../../test/screens';
import { settleIpc } from '../../test/settle';
import { MigrationRejectFlow, outcomeOf } from './MigrationRejectFlow';
import { APPLICATION_REJECT_RULE, SOURCECREDENTIAL_REJECT_RULE } from './PlanDetailScreen';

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
  namespace: 'apprafter-system',
  name: 'platform-pending',
  created: '2026-10-16T09:30:00Z',
  phase: 'pending-approval',
  approvedAt: null,
  approvedBy: null,
  scope: {
    scopeType: 'platform',
    application: null,
    components: ['cilium', 'cert-manager'],
    sourceCredential: null,
  },
  trigger: {
    triggerType: 'platform-upgrade',
    field: 'spec.version',
    from: '0.2.1',
    to: '0.2.2',
    approvedSpecHash: 'sha256:plat123',
  },
  risks: {
    classification: 'requires-restart',
    classifications: ['requires-restart'],
    estimatedDowntime: '1m',
    dataVolume: null,
    reversible: true,
    requiresFullBackup: false,
  },
  changes: [
    {
      changeType: 'version-bump',
      field: 'spec.version',
      classification: 'requires-restart',
      severity: 2,
      from: '0.2.1',
      to: '0.2.2',
    },
  ],
  planSteps: [
    {
      step: 1,
      action: 'Drain node and roll platform components',
      estimatedDuration: '2m',
      reversible: true,
    },
  ],
  approvers: [],
};

const heldRejectPlan = (result: JsonValue, gesture: 'os' | 'store_secret' = 'os') =>
  mockOps().registerPlan(
    {
      class: 'bounded',
      title: "Reject migration plan 'platform-pending' in 'apprafter-system'",
      target: 'prod-eu',
      changes: [
        {
          kind: 'MigrationPlan',
          object: 'platform-pending',
          action: 'update',
          detail: 'Writes status.phase = rejected on this reviewed platform MigrationPlan.',
        },
      ],
    },
    { end: () => ({ result }) },
    gesture,
  );

const prepareOf = (
  end: () => { result: JsonValue },
): ((form: MigrationRejectForm) => Promise<number>) =>
  mock(
    (): Promise<number> =>
      Promise.resolve(
        mockOps().startRead('Reject migration plan · platform-pending', 'prod-eu', { end }),
      ),
  );

function renderFlow(
  over: {
    readonly target?: string;
    readonly namespace?: string;
    readonly name?: string;
    readonly viewedDetail?: MigrationPlanDetail;
    readonly prepare?: ((form: MigrationRejectForm) => Promise<number>) | undefined;
    readonly onRan?: () => void;
    readonly info?: AppInfo;
  } = {},
) {
  const onCheckStatus = mock();
  const onClose = mock();
  const node: ReactNode = (
    <MigrationRejectFlow
      target={over.target ?? 'prod-eu'}
      namespace={over.namespace ?? 'apprafter-system'}
      name={over.name ?? 'platform-pending'}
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

const REVIEW_DIALOG = "Reject migration plan 'platform-pending' in 'apprafter-system'";

test('happy path: prepares pending platform plan, shows components & review facts, confirms via OS gesture, shows recorded receipt, and Check status refreshes', async () => {
  const user = userEvent.setup();
  const onRan = mock();
  const { onCheckStatus, onClose } = renderFlow({ onRan });
  const dialog = await screen.findByRole('dialog', { name: REVIEW_DIALOG });
  expect(within(dialog).getByText('cilium')).toBeTruthy();
  expect(within(dialog).getByText('cert-manager')).toBeTruthy();
  expect(within(dialog).getByText('sha256:plat123')).toBeTruthy();
  expect(within(dialog).getByText(/Drain node and roll platform components/)).toBeTruthy();
  expect(within(dialog).queryByText(/This plan changed since you opened it/) === null).toBe(true);

  await user.click(within(dialog).getByRole('button', { name: 'Reject plan' }));

  const receipts = await screen.findAllByText(/status\.phase = rejected accepted by the apiserver/);
  expect(receipts.length).toBeGreaterThanOrEqual(1);
  expect(onRan).toHaveBeenCalledTimes(1);

  await user.click(screen.getByRole('button', { name: 'Check status' }));
  expect(onCheckStatus).toHaveBeenCalledTimes(1);
  expect(onClose).toHaveBeenCalledTimes(1);
});

test('platform rejection modal omits Missing approvedSpecHash and shows rollback pin snapshot', async () => {
  const platDetail: MigrationPlanDetail = {
    ...DETAIL,
    phase: null,
    trigger: { ...DETAIL.trigger, approvedSpecHash: null },
    changes: [],
    planSteps: [],
    previousSpecSnapshot: { pin: null },
  };
  const prepare = prepareOf(() => ({
    result: {
      prepare: 'ready',
      detail: platDetail,
      plan: heldRejectPlan({
        reject: 'patched',
        target: 'prod-eu',
        namespace: 'apprafter-system',
        name: 'platform-pending',
        rejection: { rejection: 'recorded' },
      }),
    } as unknown as JsonValue,
  }));
  renderFlow({ viewedDetail: platDetail, prepare });
  const dialog = await screen.findByRole('dialog', { name: REVIEW_DIALOG });
  expect(within(dialog).queryByText(/Missing approvedSpecHash/)).toBeNull();
  expect(within(dialog).getByText(/Platform-scope plans anchor rollback/)).toBeTruthy();
  expect(within(dialog).getByText('pending-approval')).toBeTruthy();
  expect(within(dialog).getByText('unpinned (channel-following)')).toBeTruthy();
});

test('when the held snapshot drifted from viewedDetail, warns explicitly and never auto-executes', async () => {
  const heldDetail: MigrationPlanDetail = {
    ...DETAIL,
    scope: { ...DETAIL.scope, components: ['cilium', 'cert-manager', 'argocd'] },
  };
  let executeCalls = 0;
  const plan = mockOps().registerPlan(
    {
      class: 'bounded',
      title: REVIEW_DIALOG,
      target: 'prod-eu',
      changes: [
        { kind: 'MigrationPlan', object: 'platform-pending', action: 'update', detail: 'patch' },
      ],
    },
    {
      end: () => {
        executeCalls += 1;
        return {
          result: {
            reject: 'patched',
            target: 'prod-eu',
            namespace: 'apprafter-system',
            name: 'platform-pending',
            rejection: { rejection: 'recorded' },
          },
        };
      },
    },
    'os',
  );
  const prepare = prepareOf(() => ({
    result: { prepare: 'ready', detail: heldDetail, plan } as unknown as JsonValue,
  }));
  renderFlow({ viewedDetail: DETAIL, prepare });
  const dialog = await screen.findByRole('dialog', { name: REVIEW_DIALOG });
  expect(within(dialog).getByText(/This plan changed since you opened it/)).toBeTruthy();
  expect(within(dialog).getByText('argocd')).toBeTruthy();
  await settleIpc();
  expect(executeCalls).toBe(0);
});

test('cancelling discards held plan and non-OS gesture or non-platform scope fails closed', async () => {
  const user = userEvent.setup();
  const plan = heldRejectPlan({
    reject: 'patched',
    target: 'prod-eu',
    namespace: 'apprafter-system',
    name: 'platform-pending',
    rejection: { rejection: 'recorded' },
  });
  const prepare = prepareOf(() => ({
    result: { prepare: 'ready', detail: DETAIL, plan } as unknown as JsonValue,
  }));
  const { onClose } = renderFlow({ prepare });
  const dialog = await screen.findByRole('dialog', { name: REVIEW_DIALOG });
  await user.click(within(dialog).getByRole('button', { name: 'Cancel' }));
  expect(onClose).toHaveBeenCalledTimes(1);

  const err = await api.opExecute(plan.opId, new Channel()).catch((e: unknown) => e);
  expect((err as api.IpcError).error.code).toBe(DESKTOP_ERROR_CODES.PLAN_NOT_FOUND);
  cleanup();
  resetOperations();
  resetHeldPlans();

  const nonOsPlan = heldRejectPlan(
    {
      reject: 'patched',
      target: 'prod-eu',
      namespace: 'apprafter-system',
      name: 'platform-pending',
      rejection: { rejection: 'recorded' },
    },
    'store_secret',
  );
  const nonOsPrepare = prepareOf(() => ({
    result: { prepare: 'ready', detail: DETAIL, plan: nonOsPlan } as unknown as JsonValue,
  }));
  renderFlow({ prepare: nonOsPrepare });
  expect(await screen.findByText(/did not match target prod-eu/)).toBeTruthy();
});

test('prepare refusals cover unsupported_scope (application in apprafter-system, sourcecredential, unknown, omitted) plus missing/not_pending/unholdable without holding a plan', async () => {
  const cases: readonly [JsonValue, RegExp | string][] = [
    [
      {
        why: 'unsupported_scope',
        namespace: 'apprafter-system',
        name: 'app-in-system',
        observedScope: 'application',
      },
      APPLICATION_REJECT_RULE,
    ],
    [
      {
        why: 'unsupported_scope',
        namespace: 'apprafter-system',
        name: 'sc-in-system',
        observedScope: 'sourcecredential',
      },
      SOURCECREDENTIAL_REJECT_RULE,
    ],
    [
      {
        why: 'unsupported_scope',
        namespace: 'apprafter-system',
        name: 'other',
        observedScope: 'custom',
      },
      /only platform-scope MigrationPlans may be rejected/,
    ],
    [
      { why: 'unsupported_scope', namespace: 'apprafter-system', name: 'unnamed' },
      /records no scope type/,
    ],
    [
      { why: 'missing', namespace: 'apprafter-system', name: 'platform-pending' },
      /No MigrationPlan found/,
    ],
    [
      {
        why: 'not_pending',
        namespace: 'apprafter-system',
        name: 'platform-pending',
        observed: 'approved',
      },
      /in phase “approved”/,
    ],
    [
      { why: 'not_pending', namespace: 'apprafter-system', name: 'platform-pending' },
      /records no status phase yet/,
    ],
    [
      { why: 'unholdable_identity', namespace: 'apprafter-system', name: 'platform-pending' },
      /lacks a holdable cluster identity/,
    ],
  ];

  for (const [why, expected] of cases) {
    const prepare = prepareOf(() => ({
      result: { prepare: 'refused', why } as unknown as JsonValue,
    }));
    renderFlow({ prepare });
    if (typeof expected === 'string') {
      expect(await screen.findByText((text) => text.includes(expected))).toBeTruthy();
    } else {
      expect(await screen.findByText(expected)).toBeTruthy();
    }
    cleanup();
    resetOperations();
  }
});

test('execute outcomes cover conflict, 403/422 refused, unknown with/without observedPhase, not_attempted, no_longer_as_reviewed, wrong_target, and unreadable', async () => {
  const user = userEvent.setup();
  const cases: readonly [JsonValue, RegExp][] = [
    [
      {
        reject: 'patched',
        target: 'prod-eu',
        namespace: 'apprafter-system',
        name: 'platform-pending',
        rejection: { rejection: 'conflict' },
      },
      /Rejection stopped cleanly on conflict \(409\)/,
    ],
    [
      {
        reject: 'patched',
        target: 'prod-eu',
        namespace: 'apprafter-system',
        name: 'platform-pending',
        rejection: { rejection: 'refused', kind: 'forbidden' },
      },
      /Rejection patch was denied \(forbidden\)/,
    ],
    [
      {
        reject: 'patched',
        target: 'prod-eu',
        namespace: 'apprafter-system',
        name: 'platform-pending',
        rejection: { rejection: 'unknown', observedPhase: 'rejected' },
      },
      /single follow-up readback observed phase “rejected”/,
    ],
    [
      {
        reject: 'patched',
        target: 'prod-eu',
        namespace: 'apprafter-system',
        name: 'platform-pending',
        rejection: { rejection: 'unknown' },
      },
      /could not confirm its phase/,
    ],
    [
      {
        reject: 'patched',
        target: 'prod-eu',
        namespace: 'apprafter-system',
        name: 'platform-pending',
        rejection: { rejection: 'not_attempted' },
      },
      /never sent/,
    ],
    [
      {
        reject: 'refused',
        why: {
          refused: 'no_longer_as_reviewed',
          namespace: 'apprafter-system',
          name: 'platform-pending',
        },
      },
      /changed between review and confirmation/,
    ],
    [
      {
        reject: 'refused',
        why: { refused: 'wrong_target', expected: 'staging', carried: 'prod-eu' },
      },
      /changed from “prod-eu” to “staging”/,
    ],
    [{ unexpected: true }, /did not match the expected receipt shape/],
  ];

  for (const [payload, expected] of cases) {
    const plan = heldRejectPlan(payload);
    const prepare = prepareOf(() => ({
      result: { prepare: 'ready', detail: DETAIL, plan } as unknown as JsonValue,
    }));
    renderFlow({ prepare });
    const dialog = await screen.findByRole('dialog', { name: REVIEW_DIALOG });
    await user.click(within(dialog).getByRole('button', { name: 'Reject plan' }));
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
  await user.click(within(dialog).getByRole('button', { name: 'Reject plan' }));
  expect(
    await within(dialog).findByText(/That password is not right|Authentication failure/i),
  ).toBeTruthy();
  expect(screen.queryByText(/status\.phase = rejected accepted/) === null).toBe(true);
});

test('locking while open discards the held review plan cleanly', async () => {
  const plan = heldRejectPlan({
    reject: 'patched',
    target: 'prod-eu',
    namespace: 'apprafter-system',
    name: 'platform-pending',
    rejection: { rejection: 'recorded' },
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

test('outcomeOf validates shapes and rejects malformed payloads', () => {
  expect(
    outcomeOf({
      reject: 'patched',
      namespace: 'a',
      name: 'b',
      rejection: { rejection: 'recorded' },
    }),
  ).toEqual({
    reject: 'patched',
    namespace: 'a',
    name: 'b',
    rejection: { rejection: 'recorded' },
  });
  expect(outcomeOf({ reject: 'patched', namespace: 'a' } as unknown as JsonValue)).toEqual({
    reject: 'unreadable',
  });
});
