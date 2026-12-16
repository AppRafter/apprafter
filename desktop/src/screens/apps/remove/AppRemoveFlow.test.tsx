// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The mounted Remove owner (WI-1100) over the integrated mock client, as the AddAppFlow tests
// mount theirs: the ask's mapping to the wire is asserted on the REAL call (the route's target
// and the selected registration only — the group label has no field to arrive in), a held
// destructive review cancelled before its confirm is discarded and refuses `op_execute`
// forever (no write), a confirmed run shows the receipts exactly as they answer (an accepted
// request is never worded as gone; a confirmed disappearance says so; WI-1172: an AMBIGUOUS
// delete keeps its own `no verdict` fact, never a disappearance claim), a stopped run names the
// partial finalizer change beside the denied delete and the untouched tail, and the one way on
// — Check applications — is read-only: the host's callback, never a re-execute.
import { afterEach, beforeEach, expect, mock, test } from 'bun:test';
import { Channel } from '@tauri-apps/api/core';
import { clearMocks } from '@tauri-apps/api/mocks';
import { cleanup, screen, waitFor, within } from '@testing-library/react';
import type { ReactNode } from 'react';
import * as api from '../../../ipc/api';
import type { AppRemoveForm } from '../../../ipc/generated/AppRemoveForm';
import { DESKTOP_ERROR_CODES } from '../../../ipc/generated/errors';
import type { JsonValue } from '../../../ipc/generated/serde_json/JsonValue';
import { resetHeldPlans } from '../../../ipc/heldPlans';
import { resetLifecycle } from '../../../ipc/lifecycle';
import { installMockIpc, mockOps } from '../../../ipc/mock';
import { resetOperations } from '../../../ipc/operations';
import { renderScreen } from '../../../test/screens';
import { settleIpc } from '../../../test/settle';
import type { AppRemoveAsk } from './AppRemove';
import { AppRemoveFlow, outcomeOf } from './AppRemoveFlow';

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

const ask = (over: Partial<AppRemoveAsk> = {}): AppRemoveAsk => ({
  registration: 'web-prod',
  scope: { scope: 'exact_registration', registration: 'web-prod' },
  keepData: false,
  ...over,
});

/** A real destructive plan in the same engine the page's confirm runs, answering `result`. */
const heldRemovePlan = (result: JsonValue) =>
  mockOps().registerPlan(
    {
      class: 'destructive',
      title: "Remove Argo CD Application 'web-prod'",
      target: 'prod-eu',
      changes: [
        {
          kind: 'ArgoApplication',
          object: 'web-prod',
          action: 'delete',
          detail: 'workloads: web, web-worker',
        },
      ],
    },
    { end: () => ({ result }) },
  );

/** The prepare read the injected wire starts: one completed typed answer. */
const prepareOf = (end: () => { result: JsonValue }): ((form: AppRemoveForm) => Promise<number>) =>
  mock(
    (): Promise<number> =>
      Promise.resolve(mockOps().startRead('Remove application · web-prod', 'prod-eu', { end })),
  );

const renderFlow = (
  over: {
    readonly ask?: AppRemoveAsk;
    readonly prepare?: ((form: AppRemoveForm) => Promise<number>) | undefined;
    readonly target?: string;
  } = {},
) => {
  const onCheckApplications = mock();
  const onClose = mock();
  const node: ReactNode = (
    <AppRemoveFlow
      target={over.target ?? 'prod-eu'}
      ask={over.ask ?? ask()}
      prepare={over.prepare}
      onCheckApplications={onCheckApplications}
      onClose={onClose}
    />
  );
  const user = renderScreen(node);
  return { user, onCheckApplications, onClose };
};

const readyPrepare = (plan: ReturnType<typeof heldRemovePlan>) =>
  prepareOf(() => ({ result: { prepare: 'ready', plan } as unknown as JsonValue }));

const refusedPrepare = () =>
  prepareOf(() => ({
    result: {
      prepare: 'refused',
      why: { why: 'missing', selected: 'web-prod' },
    } as unknown as JsonValue,
  }));

test('the ask maps to the wire exactly: the route target and the selected name only — never the group label', async () => {
  const prepare = refusedPrepare();
  const { user } = renderFlow({
    ask: ask({ scope: { scope: 'logical_group', application: 'acme-web' }, keepData: true }),
    prepare,
  });
  // The typed refusal surfaces in its own words: the flow asked, the native side answered.
  await screen.findByText(/No registration answers for “web-prod”/);
  expect(prepare).toHaveBeenCalledTimes(1);
  expect(prepare).toHaveBeenCalledWith({
    target: 'prod-eu',
    registration: 'web-prod',
    scope: 'logical_group',
    keepData: true,
  });
  await user.click(screen.getByRole('button', { name: 'Back' }));
});

test('cancel before the confirm discards the held review: the execute refuses forever', async () => {
  const inner = heldRemovePlan({
    removed: 'applied',
    receipts: [
      {
        registration: 'web-prod',
        target: 'prod-eu',
        namespace: 'argocd',
        finalizers: null,
        delete: { outcome: 'requested' },
      },
    ],
  } as unknown as JsonValue);
  const { user, onClose } = renderFlow({ prepare: readyPrepare(inner) });
  const confirm = await screen.findByRole('dialog', {
    name: "Remove Argo CD Application 'web-prod'",
  });
  // The destructive dialog names the target and guards on the selected registration.
  expect(confirm.textContent).toContain('prod-eu');
  await user.type(within(confirm).getByLabelText(/Type web-prod to confirm/), 'web-prod');
  await user.click(within(confirm).getByRole('button', { name: 'Cancel' }));
  await waitFor(() => expect(onClose).toHaveBeenCalledTimes(1));
  expect(screen.queryByText('Removal receipts')).toBeNull();
  await settleIpc();
  const refused = await api.opExecute(inner.opId, new Channel()).catch((e: unknown) => e);
  expect((refused as api.IpcError).error.code).toBe(DESKTOP_ERROR_CODES.PLAN_NOT_FOUND);
});

test('confirmed: receipts answer exactly as asked for — requested is not gone, the plan is spent once', async () => {
  const inner = heldRemovePlan({
    removed: 'applied',
    receipts: [
      {
        registration: 'web-prod',
        target: 'prod-eu',
        namespace: 'argocd',
        finalizers: null,
        delete: { outcome: 'requested' },
      },
      {
        registration: 'docs-prod',
        target: 'prod-eu',
        namespace: 'argocd',
        finalizers: null,
        delete: { outcome: 'already_gone' },
      },
    ],
  } as unknown as JsonValue);
  const { user, onCheckApplications, onClose } = renderFlow({ prepare: readyPrepare(inner) });
  const confirm = await screen.findByRole('dialog', {
    name: "Remove Argo CD Application 'web-prod'",
  });
  await user.type(within(confirm).getByLabelText(/Type web-prod to confirm/), 'web-prod');
  await user.click(within(confirm).getByRole('button', { name: 'Remove application' }));
  // The outcome survives the confirm's close, and says what each registration got — no
  // disappearance claimed where only a request was accepted. Both dialogs have the same title.
  await screen.findByText(/Every reviewed registration answered definitively/);
  const outcome = screen.getByRole('dialog', {
    name: "Remove Argo CD Application 'web-prod'",
  });
  expect(
    within(outcome).getByText(
      'removal requested — the server accepted the delete; this is not a confirmed disappearance',
    ),
  ).toBeDefined();
  expect(
    within(outcome).getByText('already gone — the server confirms nothing answers under this name'),
  ).toBeDefined();
  expect(
    within(outcome).getByText(/Every reviewed registration answered definitively/),
  ).toBeDefined();
  // The one acknowledged way on: the host's read-only list action — never a re-execute.
  await user.click(within(outcome).getByRole('button', { name: 'Check applications' }));
  expect(onCheckApplications).toHaveBeenCalledTimes(1);
  expect(onClose).not.toHaveBeenCalled();
  await settleIpc();
  const refused = await api.opExecute(inner.opId, new Channel()).catch((e: unknown) => e);
  expect((refused as api.IpcError).error.code).toBe(DESKTOP_ERROR_CODES.PLAN_NOT_FOUND);
});

test('a stopped run keeps every stage its own fact with its exact scope, and the untouched tail is named — nothing is retried', async () => {
  // The native partial fixture's shape (WI-1168): ONE actually ACCEPTED delete
  // first, THEN a definitively denied one — each receipt names its own run
  // scope — and the untouched third member is the named, never-attempted tail.
  const inner = heldRemovePlan({
    removed: 'stopped',
    receipts: [
      {
        registration: 'web-prod',
        target: 'prod-eu',
        namespace: 'argocd',
        finalizers: null,
        delete: { outcome: 'requested' },
      },
      {
        registration: 'web-dev',
        target: 'prod-eu',
        namespace: 'argocd',
        finalizers: null,
        delete: { outcome: 'refused', kind: 'forbidden' },
      },
    ],
    notAttempted: ['web-stage'],
  } as unknown as JsonValue);
  const { user, onCheckApplications } = renderFlow({ prepare: readyPrepare(inner) });
  const confirm = await screen.findByRole('dialog', {
    name: "Remove Argo CD Application 'web-prod'",
  });
  await user.type(within(confirm).getByLabelText(/Type web-prod to confirm/), 'web-prod');
  await user.click(within(confirm).getByRole('button', { name: 'Remove application' }));
  await screen.findByText(/Never attempted: web-stage/);
  const outcome = screen.getByRole('dialog', {
    name: "Remove Argo CD Application 'web-prod'",
  });
  // The accepted stage keeps its own fact: an accepted request, never folded
  // into the refusal, never worded as gone.
  expect(
    within(outcome).getByText(
      'removal requested — the server accepted the delete; this is not a confirmed disappearance',
    ),
  ).toBeDefined();
  // The denied stage names its own request and scope: which operation, on
  // which object, in which namespace, on which target, the right the request
  // needs, the cause (permission, not authentication) and the next action —
  // scoped to this one delete, never a cluster-wide claim, never a retry.
  expect(
    within(outcome).getByText(
      "refused (forbidden) — the server denied the delete on Argo CD Application 'web-dev' in namespace 'argocd' on target 'prod-eu' (this request needs delete on applications.argoproj.io in that namespace): the account lacks that right — grant it or use an account that has it. This delete did not go through; nothing is re-sent here — ask for a new review.",
    ),
  ).toBeDefined();
  expect(
    within(outcome).getByText(/The run stopped before every reviewed registration/),
  ).toBeDefined();
  expect(within(outcome).getByText(/Never attempted: web-stage/)).toBeDefined();
  await user.click(within(outcome).getByRole('button', { name: 'Check applications' }));
  expect(onCheckApplications).toHaveBeenCalledTimes(1);
});

test('an ambiguous delete keeps its own fact: no verdict is worded, never a disappearance, and the way on stays read-only', async () => {
  // The dedicated UI regression for the AMBIGUOUS delete receipt (the run answered, but
  // this delete's outcome did not): its own wording stands — `no verdict` — never folded
  // into `already gone` or `removal requested`, and the plan is spent once with the
  // host's read-only Check applications as the one way on.
  const inner = heldRemovePlan({
    removed: 'applied',
    receipts: [
      {
        registration: 'web-prod',
        target: 'prod-eu',
        namespace: 'argocd',
        finalizers: null,
        delete: { outcome: 'unknown' },
      },
    ],
  } as unknown as JsonValue);
  const { user, onCheckApplications, onClose } = renderFlow({ prepare: readyPrepare(inner) });
  const confirm = await screen.findByRole('dialog', {
    name: "Remove Argo CD Application 'web-prod'",
  });
  await user.type(within(confirm).getByLabelText(/Type web-prod to confirm/), 'web-prod');
  await user.click(within(confirm).getByRole('button', { name: 'Remove application' }));
  // The run answered definitively as a run — the receipt's own answer is the ambiguous one.
  await screen.findByText(/Every reviewed registration answered definitively/);
  const outcome = screen.getByRole('dialog', {
    name: "Remove Argo CD Application 'web-prod'",
  });
  // The ambiguous delete says exactly its own words: whether the delete landed is not
  // known, and the list is the way to learn — never a gone claim, never a requested claim.
  expect(
    within(outcome).getByText(
      'no verdict — whether the delete landed is not known; read the list to learn',
    ),
  ).toBeDefined();
  expect(within(outcome).queryByText(/already gone/)).toBeNull();
  expect(within(outcome).queryByText(/removal requested/)).toBeNull();
  expect(within(outcome).queryByText(/the server confirms nothing answers/)).toBeNull();
  // No retry: the plan is spent once; the acknowledged way on is the host's read-only
  // list action, and the overlay (with the ambiguous receipt above the row) stays up.
  await user.click(within(outcome).getByRole('button', { name: 'Check applications' }));
  expect(onCheckApplications).toHaveBeenCalledTimes(1);
  expect(onClose).not.toHaveBeenCalled();
  await settleIpc();
  const refused = await api.opExecute(inner.opId, new Channel()).catch((e: unknown) => e);
  expect((refused as api.IpcError).error.code).toBe(DESKTOP_ERROR_CODES.PLAN_NOT_FOUND);
});

test('a run that ends failed keeps the failure up past the confirm’s own settled close', async () => {
  const inner = mockOps().registerPlan(
    {
      class: 'destructive',
      title: "Remove Argo CD Application 'web-prod'",
      target: 'prod-eu',
      changes: [],
    },
    {
      end: () => ({
        error: {
          code: null,
          message: 'the cluster refused the delete',
          help: null,
          causes: [],
          fields: {},
        },
      }),
    },
  );
  const { user, onCheckApplications, onClose } = renderFlow({ prepare: readyPrepare(inner) });
  const confirm = await screen.findByRole('dialog', {
    name: "Remove Argo CD Application 'web-prod'",
  });
  await user.type(within(confirm).getByLabelText(/Type web-prod to confirm/), 'web-prod');
  await user.click(within(confirm).getByRole('button', { name: 'Remove application' }));
  // The inner confirm closes itself after the run; the failure stays, and this overlay —
  // with it the facts above the row whose disappearance it reports — stands.
  await screen.findByText(/the cluster refused the delete/);
  const failure = screen.getByRole('dialog', {
    name: "Remove Argo CD Application 'web-prod'",
  });
  expect(within(failure).getByText(/the cluster refused the delete/)).toBeDefined();
  expect(onClose).not.toHaveBeenCalled();
  await user.click(within(failure).getByRole('button', { name: 'Check applications' }));
  expect(onCheckApplications).toHaveBeenCalledTimes(1);
});

test('outcomeOf: a result that is not the typed answer claims nothing', () => {
  expect(outcomeOf({ removed: 'applied' } as unknown as JsonValue).removed).toBe('applied');
  expect(outcomeOf({ applied: 'created', name: 'web' } as unknown as JsonValue).removed).toBe(
    'unreadable',
  );
  expect(outcomeOf(null).removed).toBe('unreadable');
});
