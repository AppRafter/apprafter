// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The mounted Restart owner (WI-1111) over the integrated mock client, as the AppRemoveFlow
// tests mount theirs: the ask's mapping to the wire is asserted on the REAL call (the route's
// target, the read's own registration, and the explicit one/every scope — nothing beside
// them), a held bounded review cancelled before its confirm is discarded and refuses
// `op_execute` forever (no write), the bounded confirm asks NO destructive gesture and NO
// typed name, a confirmed run shows the per-workload receipts exactly as they answer (a
// requested roll is never a finished rollout; the record's fact rides beside it), a stopped
// run names the partial writes and the untouched tail, and the result — or the failure —
// stays up past the confirm's own settled close. Check status is the one way on: the host's
// read-only re-read, never a re-execute.
import { afterEach, beforeEach, expect, mock, test } from 'bun:test';
import { Channel } from '@tauri-apps/api/core';
import { clearMocks } from '@tauri-apps/api/mocks';
import { cleanup, screen, waitFor, within } from '@testing-library/react';
import type { ReactNode } from 'react';
import * as api from '../../../ipc/api';
import type { AppRestartForm } from '../../../ipc/generated/AppRestartForm';
import { DESKTOP_ERROR_CODES } from '../../../ipc/generated/errors';
import type { JsonValue } from '../../../ipc/generated/serde_json/JsonValue';
import { resetHeldPlans } from '../../../ipc/heldPlans';
import { resetLifecycle } from '../../../ipc/lifecycle';
import { installMockIpc, mockOps } from '../../../ipc/mock';
import { resetOperations } from '../../../ipc/operations';
import { renderScreen } from '../../../test/screens';
import { settleIpc } from '../../../test/settle';
import type { AppRestartAsk } from './AppRestart';
import { AppRestartFlow, outcomeOf } from './AppRestartFlow';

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

const ask = (over: Partial<AppRestartAsk> = {}): AppRestartAsk => ({
  registration: 'web-prod',
  scope: { scope: 'every' },
  ...over,
});

/** A real bounded plan in the same engine the page's confirm runs, answering `result` —
 *  the rows in the native prepare's own shape: one Deployment roll row per workload
 *  (asking by the desired replica count), a record row only where the CR is held, and a
 *  CR absent at prepare said on the roll row with no fictitious Update row. */
const heldRestartPlan = (result: JsonValue) =>
  mockOps().registerPlan(
    {
      class: 'bounded',
      title: "Restart application 'web-prod'",
      target: 'prod-eu',
      changes: [
        {
          kind: 'Deployment',
          object: 'web',
          action: 'update',
          detail: 'namespace web — request restart of the Deployment with 3 desired replica(s)',
        },
        {
          kind: 'Application',
          object: 'web',
          action: 'update',
          detail: 'namespace web — the record under apprafter.io/restarted-at',
        },
        {
          kind: 'Deployment',
          object: 'jobs',
          action: 'update',
          detail:
            'namespace web — request restart of the Deployment with 1 desired replica(s); no Application found; no record will be written',
        },
      ],
    },
    { end: () => ({ result }) },
  );

/** The prepare read the injected wire starts: one completed typed answer. */
const prepareOf = (end: () => { result: JsonValue }): ((form: AppRestartForm) => Promise<number>) =>
  mock(
    (): Promise<number> =>
      Promise.resolve(mockOps().startRead('Restart application · web-prod', 'prod-eu', { end })),
  );

const renderFlow = (
  over: {
    readonly ask?: AppRestartAsk;
    readonly prepare?: ((form: AppRestartForm) => Promise<number>) | undefined;
    readonly target?: string;
  } = {},
) => {
  const onCheckStatus = mock();
  const onClose = mock();
  const node: ReactNode = (
    <AppRestartFlow
      target={over.target ?? 'prod-eu'}
      ask={over.ask ?? ask()}
      prepare={over.prepare}
      onCheckStatus={onCheckStatus}
      onClose={onClose}
    />
  );
  const user = renderScreen(node);
  return { user, onCheckStatus, onClose };
};

const readyPrepare = (plan: ReturnType<typeof heldRestartPlan>) =>
  prepareOf(() => ({ result: { prepare: 'ready', plan } as unknown as JsonValue }));

const refusedPrepare = () =>
  prepareOf(() => ({
    result: {
      prepare: 'refused',
      why: { why: 'missing', selected: 'web-prod' },
    } as unknown as JsonValue,
  }));

test('the ask maps to the wire exactly: the route target, the registration and the explicit scope', async () => {
  const prepare = refusedPrepare();
  const { user, onClose } = renderFlow({
    ask: ask({ scope: { scope: 'one', workload: 'web' } }),
    prepare,
  });
  // The typed refusal surfaces in its own words: the flow asked, the native side answered.
  await screen.findByText(/No visible registration answers for “web-prod”/);
  expect(prepare).toHaveBeenCalledTimes(1);
  expect(prepare).toHaveBeenCalledWith({
    target: 'prod-eu',
    registration: 'web-prod',
    scope: { scope: 'one', workload: 'web' },
  });
  await user.click(screen.getByRole('button', { name: 'Back' }));
  await waitFor(() => expect(onClose).toHaveBeenCalledTimes(1));
});

test('the bounded confirm asks no typed name, and cancel before it discards the held review', async () => {
  const inner = heldRestartPlan({
    restarted: 'applied',
    at: '2026-11-29T12:00:00Z',
    receipts: [
      {
        workload: 'web',
        namespace: 'web',
        roll: { roll: 'requested' },
        record: { record: 'recorded' },
      },
    ],
  } as unknown as JsonValue);
  const { user, onClose } = renderFlow({ prepare: readyPrepare(inner) });
  const confirm = await screen.findByRole('dialog', {
    name: "Restart application 'web-prod'",
  });
  // Bounded: the dialog names the target and carries no destructive guard at all.
  expect(confirm.textContent).toContain('prod-eu');
  expect(within(confirm).queryByLabelText(/Type .* to confirm/)).toBeNull();
  // The rows ask the restart by the desired replica count — never "pods replaced" — and
  // a CR absent at prepare is said on that workload's one roll row, with the record
  // promised only where the Application exists; the body makes no two-writes claim.
  expect(confirm.textContent).toContain(
    'request restart of the Deployment with 3 desired replica(s)',
  );
  expect(confirm.textContent).toContain('no Application found; no record will be written');
  expect(confirm.textContent).toContain('only where one exists');
  expect(confirm.textContent).not.toContain('two writes');
  // WI-1167: the review says what the roll does to the pods it replaces — the env refresh
  // on the unchanged template — and what it cannot repair, in the CLI's own words.
  expect(confirm.textContent).toContain(
    'The pod template does not change: the new pods start from the spec that is already applied, so they pick up Secret and ConfigMap values that changed since the old pods started.',
  );
  expect(confirm.textContent).toContain(
    'It is not a remedy for failing probes — a pod that crashes on this template will crash again on it.',
  );
  await user.click(within(confirm).getByRole('button', { name: 'Cancel' }));
  await waitFor(() => expect(onClose).toHaveBeenCalledTimes(1));
  expect(screen.queryByText('Restart receipts')).toBeNull();
  await settleIpc();
  const refused = await api.opExecute(inner.opId, new Channel()).catch((e: unknown) => e);
  expect((refused as api.IpcError).error.code).toBe(DESKTOP_ERROR_CODES.PLAN_NOT_FOUND);
});

test('confirmed: receipts answer exactly as asked for — requested is not a finished rollout, the record rides beside it', async () => {
  const inner = heldRestartPlan({
    restarted: 'applied',
    at: '2026-11-29T12:00:00Z',
    receipts: [
      {
        workload: 'web',
        namespace: 'web',
        roll: { roll: 'requested' },
        record: { record: 'recorded' },
      },
      {
        workload: 'jobs',
        namespace: 'web',
        roll: { roll: 'requested' },
        record: { record: 'absent' },
      },
    ],
  } as unknown as JsonValue);
  const { user, onCheckStatus, onClose } = renderFlow({ prepare: readyPrepare(inner) });
  const confirm = await screen.findByRole('dialog', {
    name: "Restart application 'web-prod'",
  });
  await user.click(within(confirm).getByRole('button', { name: 'Restart workloads' }));
  // The outcome survives the confirm's settled close, and says what each workload got — no
  // finished rollout claimed where only a request was accepted; the absent CR is its own row.
  await screen.findByText('recorded — the restart record was written on the workload’s CR');
  const outcome = screen.getByRole('dialog', {
    name: "Restart application 'web-prod'",
  });
  const requestedRolls = within(outcome).getAllByText(
    'roll requested — the server accepted the pod-template annotation; a controller replaces the pods afterwards, and this is not a finished rollout',
  );
  expect(requestedRolls.length).toBe(2);
  expect(
    within(outcome).getByText('recorded — the restart record was written on the workload’s CR'),
  ).toBeDefined();
  expect(
    within(outcome).getByText(
      'absent — the workload’s CR was not there at the run, so there was no record to write; the roll above stands on its own',
    ),
  ).toBeDefined();
  expect(
    within(outcome).getByText(
      'Every held workload answered definitively. A requested roll is not a finished rollout — a controller replaces the pods afterwards; Check status reads the registration as it answers now.',
    ),
  ).toBeDefined();
  expect(within(outcome).queryByText(/rollout complete/i)).toBeNull();
  // The one acknowledged way on: the host's read-only status re-read — never a re-execute.
  await user.click(within(outcome).getByRole('button', { name: 'Check status' }));
  expect(onCheckStatus).toHaveBeenCalledTimes(1);
  expect(onClose).not.toHaveBeenCalled();
  await settleIpc();
  const refused = await api.opExecute(inner.opId, new Channel()).catch((e: unknown) => e);
  expect((refused as api.IpcError).error.code).toBe(DESKTOP_ERROR_CODES.PLAN_NOT_FOUND);
});

test('a stopped run shows the partial writes and the untouched tail, and nothing is retried', async () => {
  const inner = heldRestartPlan({
    restarted: 'stopped',
    at: '2026-11-29T12:00:00Z',
    receipts: [
      {
        workload: 'web',
        namespace: 'web',
        target: 'prod-eu',
        roll: { roll: 'requested' },
        record: { record: 'refused', kind: 'forbidden' },
      },
      {
        workload: 'jobs',
        namespace: 'web',
        target: 'prod-eu',
        roll: { roll: 'unknown' },
        record: { record: 'not_attempted' },
      },
    ],
    notAttempted: ['web-worker'],
  } as unknown as JsonValue);
  const { user, onCheckStatus } = renderFlow({ prepare: readyPrepare(inner) });
  const confirm = await screen.findByRole('dialog', {
    name: "Restart application 'web-prod'",
  });
  await user.click(within(confirm).getByRole('button', { name: 'Restart workloads' }));
  await screen.findByText(/Never attempted: web-worker/);
  const outcome = screen.getByRole('dialog', {
    name: "Restart application 'web-prod'",
  });
  // The requested roll beside the denied record is a partial change, never "nothing
  // happened"; the ambiguous roll stays ambiguous; the tail is named, not retried.
  expect(
    within(outcome).getByText(/The run stopped at the first workload that did not answer/),
  ).toBeDefined();
  // The denied record names its own request and scope (WI-1168): the apply,
  // the CR, its namespace, the run target, the needed right, and the cause —
  // scoped to this one apply, with the requested roll's own row kept above it.
  expect(
    within(outcome).getByText(
      "refused (forbidden) — the server denied the record apply on Application CR 'web' in namespace 'web' on target 'prod-eu' (this request needs patch on applications.apprafter.io in that namespace): the account lacks that right — grant it or use an account that has it. This record apply did not go through; nothing is re-sent here — ask for a new review.",
    ),
  ).toBeDefined();
  expect(
    within(outcome).getByText(
      'no verdict — whether the roll landed is not known; Check status reads the registration',
    ),
  ).toBeDefined();
  expect(within(outcome).getByText(/Never attempted: web-worker/)).toBeDefined();
  await user.click(within(outcome).getByRole('button', { name: 'Check status' }));
  expect(onCheckStatus).toHaveBeenCalledTimes(1);
});

test('a run that ends failed keeps the failure up past the confirm’s own settled close', async () => {
  const inner = mockOps().registerPlan(
    {
      class: 'bounded',
      title: "Restart application 'web-prod'",
      target: 'prod-eu',
      changes: [],
    },
    {
      end: () => ({
        error: {
          code: null,
          message: 'the cluster refused the restart',
          help: null,
          causes: [],
          fields: {},
        },
      }),
    },
  );
  const { user, onCheckStatus, onClose } = renderFlow({ prepare: readyPrepare(inner) });
  const confirm = await screen.findByRole('dialog', {
    name: "Restart application 'web-prod'",
  });
  await user.click(within(confirm).getByRole('button', { name: 'Restart workloads' }));
  // The inner confirm closes itself after the run; the failure stays, and this overlay —
  // with it the facts above the page whose read the run outran — stands.
  await screen.findByText(/the cluster refused the restart/);
  const failure = screen.getByRole('dialog', {
    name: "Restart application 'web-prod'",
  });
  expect(within(failure).getByText(/the cluster refused the restart/)).toBeDefined();
  expect(onClose).not.toHaveBeenCalled();
  await user.click(within(failure).getByRole('button', { name: 'Check status' }));
  expect(onCheckStatus).toHaveBeenCalledTimes(1);
});

test('outcomeOf: a result that is not the typed answer claims nothing', () => {
  expect(outcomeOf({ restarted: 'applied' }).restarted).toBe('unreadable');
  expect(outcomeOf({ restarted: 'applied', at: 'now', receipts: [null] }).restarted).toBe(
    'unreadable',
  );
  expect(
    outcomeOf({ restarted: 'stopped', at: 'now', receipts: [], notAttempted: null }).restarted,
  ).toBe('unreadable');
  expect(outcomeOf({ restarted: 'refused', why: { refused: 'review_refused' } }).restarted).toBe(
    'unreadable',
  );
  expect(outcomeOf({ removed: 'applied' } as unknown as JsonValue).restarted).toBe('unreadable');
  expect(outcomeOf(null).restarted).toBe('unreadable');
});
