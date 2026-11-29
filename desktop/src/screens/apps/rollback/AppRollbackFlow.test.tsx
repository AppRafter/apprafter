// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The mounted Rollback owner (WI-1117) over the integrated mock client, as the AppRestartFlow
// tests mount theirs: the ask's mapping to the wire is asserted on the REAL call (the four
// user-facing choices and nothing beside them), a held bounded review cancelled before its
// confirm is discarded and refuses `op_execute` forever (zero writes), the bounded confirm
// asks NO destructive gesture and NO typed name, a confirmed run's ONE receipt answers
// exactly as the write answered (a requested patch is never a completed sync; a placed pin
// is never a moved image, and Check status selects the receipt's own workload), an unknown
// or refused execute never claims a write, a truncated result renders unreadable, and the
// result — or the failure — stays up past the confirm's own settled close (the one dialog
// left on the page is the result). Check status is the one way on: the host's read-only
// re-read, never a re-execute.
import { afterEach, beforeEach, expect, mock, test } from 'bun:test';
import { Channel } from '@tauri-apps/api/core';
import { clearMocks } from '@tauri-apps/api/mocks';
import { cleanup, screen, waitFor, within } from '@testing-library/react';
import type { ReactNode } from 'react';
import * as api from '../../../ipc/api';
import type { AppRollbackForm } from '../../../ipc/generated/AppRollbackForm';
import { CORE_ERROR_CODES } from '../../../ipc/generated/core-errors';
import { DESKTOP_ERROR_CODES } from '../../../ipc/generated/errors';
import type { JsonValue } from '../../../ipc/generated/serde_json/JsonValue';
import { resetHeldPlans } from '../../../ipc/heldPlans';
import { resetLifecycle } from '../../../ipc/lifecycle';
import { installMockIpc, mockOps } from '../../../ipc/mock';
import { mockD5 } from '../../../ipc/mock/d5';
import { resetOperations } from '../../../ipc/operations';
import { renderScreen } from '../../../test/screens';
import { settleIpc } from '../../../test/settle';
import type { AppRollbackAsk } from './AppRollback';
import { AppRollbackFlow, outcomeOf } from './AppRollbackFlow';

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

const ask = (over: Partial<AppRollbackAsk> = {}): AppRollbackAsk => ({
  registration: 'web-prod',
  scope: { scope: 'registration' },
  target: { to: 'previous' },
  ...over,
});

/** A real bounded plan in the same engine the page's confirm runs, answering `result` —
 *  the rows in the native prepare's own shape: the registration's revision-change row and
 *  every workload re-rendered with it. */
const heldRollbackPlan = (result: JsonValue) =>
  mockOps().registerPlan(
    {
      class: 'bounded',
      title: "Roll back application 'web-prod' to revision 'v1.2.2'",
      target: 'prod-eu',
      changes: [
        {
          kind: 'ArgoApplication',
          object: 'web-prod',
          action: 'update',
          detail: 'Git revision v1.2.3 → v1.2.2',
        },
        {
          kind: 'Application',
          object: 'web',
          action: 'update',
          detail: 'namespace web — re-renders with the registration’s revision',
        },
      ],
    },
    { end: () => ({ result }) },
  );

/** The prepare read the injected wire starts: one completed typed answer. */
const prepareOf = (
  end: () => { result: JsonValue },
): ((form: AppRollbackForm) => Promise<number>) =>
  mock(
    (): Promise<number> =>
      Promise.resolve(mockOps().startRead('Roll back application · web-prod', 'prod-eu', { end })),
  );

const renderFlow = (
  over: {
    readonly ask?: AppRollbackAsk;
    readonly prepare?: ((form: AppRollbackForm) => Promise<number>) | undefined;
    readonly target?: string;
  } = {},
) => {
  const onCheckStatus = mock();
  const onClose = mock();
  const node: ReactNode = (
    <AppRollbackFlow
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

const readyPrepare = (plan: ReturnType<typeof heldRollbackPlan>) =>
  prepareOf(() => ({ result: { prepare: 'ready', plan } as unknown as JsonValue }));

const refusedPrepare = (why: JsonValue) =>
  prepareOf(() => ({ result: { prepare: 'refused', why } as unknown as JsonValue }));

test('the ask maps to the wire exactly: the four choices and nothing beside them', async () => {
  const prepare = refusedPrepare({ why: 'missing', selected: 'web-prod' });
  const { user, onClose } = renderFlow({ prepare });
  // The typed refusal surfaces in its own words: the flow asked, the native side answered.
  await screen.findByText(/No visible registration answers for “web-prod”/);
  expect(prepare).toHaveBeenCalledTimes(1);
  expect(prepare).toHaveBeenCalledWith({
    target: 'prod-eu',
    registration: 'web-prod',
    scope: { scope: 'registration' },
    destination: { to: 'previous' },
  });
  await user.click(screen.getByRole('button', { name: 'Back' }));
  await waitFor(() => expect(onClose).toHaveBeenCalledTimes(1));
});

test('an explicit workload pin ask names exactly its workload and its typed value', async () => {
  const digest = `sha256:${'a'.repeat(64)}`;
  const prepare = refusedPrepare({ why: 'no_op_pin', workload: 'web', current: 'reg/web:1.4.0' });
  renderFlow({
    ask: ask({
      scope: { scope: 'workload', workload: 'web' },
      target: { to: 'explicit', value: digest },
    }),
    prepare,
  });
  await screen.findByText(/already running reg\/web:1.4.0/);
  expect(prepare).toHaveBeenCalledWith({
    target: 'prod-eu',
    registration: 'web-prod',
    scope: { scope: 'workload', workload: 'web' },
    destination: { to: 'explicit', value: digest },
  });
});

test('the bounded confirm asks no typed name; cancel retires the held review with zero writes', async () => {
  // Every execute/discard the confirm makes, with its args — the wire is the fact here.
  const calls: { cmd: string; args: Record<string, unknown> | null }[] = [];
  const internals = (
    window as unknown as {
      __TAURI_INTERNALS__: { invoke: (cmd: string, args?: unknown, options?: unknown) => unknown };
    }
  ).__TAURI_INTERNALS__;
  const invoke = internals.invoke;
  internals.invoke = (cmd: string, args?: unknown, options?: unknown) => {
    calls.push({
      cmd,
      args: typeof args === 'object' && args !== null ? (args as Record<string, unknown>) : null,
    });
    return invoke(cmd, args, options);
  };
  const { user, onClose } = renderFlow();
  const confirm = await screen.findByRole('dialog', {
    name: "Roll back application 'web-prod' to revision 'v1.2.2'",
  });
  // Bounded: the dialog names the target and carries no destructive guard at all.
  expect(confirm.textContent).toContain('prod-eu');
  expect(within(confirm).queryByLabelText(/Type .* to confirm/)).toBeNull();
  // The rows are the review's own: the revision change and every workload it re-renders.
  expect(confirm.textContent).toContain('Git revision v1.2.3 → v1.2.2');
  expect(confirm.textContent).toContain("re-renders with the registration's revision");
  expect(confirm.textContent).toContain('not a completed sync');
  await user.click(within(confirm).getByRole('button', { name: 'Cancel' }));
  await waitFor(() => expect(onClose).toHaveBeenCalledTimes(1));
  expect(screen.queryByText('Rollback receipt')).toBeNull();
  await settleIpc();
  // Zero writes: nothing ever executed, and exactly one discard retired the HELD plan —
  // beside the completed prepare read's own record, which runRead discards when it ends.
  const readId = Number(mockD5().trace.find((entry) => entry.kind === 'app-rollback-start')?.id);
  expect(Number.isFinite(readId)).toBe(true);
  const executes = calls.filter((entry) => entry.cmd === 'op_execute');
  expect(executes).toEqual([]);
  const discards = calls
    .filter((entry) => entry.cmd === 'op_discard')
    .map((entry) => Number(entry.args?.opId));
  expect(discards.length).toBe(2);
  expect(discards).toContain(readId);
  const planId = discards.find((id) => id !== readId);
  expect(typeof planId).toBe('number');
  const refused = await api.opExecute(planId as number, new Channel()).catch((e: unknown) => e);
  expect((refused as api.IpcError).error.code).toBe(DESKTOP_ERROR_CODES.PLAN_NOT_FOUND);
});

test('confirmed Git: the receipt is the requested patch, and the result alone survives the settled close', async () => {
  // Every wire call of the whole journey, so the ONE prepare and ONE execute are facts.
  const calls: { cmd: string; args: Record<string, unknown> | null }[] = [];
  const internals = (
    window as unknown as {
      __TAURI_INTERNALS__: { invoke: (cmd: string, args?: unknown, options?: unknown) => unknown };
    }
  ).__TAURI_INTERNALS__;
  const invoke = internals.invoke;
  internals.invoke = (cmd: string, args?: unknown, options?: unknown) => {
    calls.push({
      cmd,
      args: typeof args === 'object' && args !== null ? (args as Record<string, unknown>) : null,
    });
    return invoke(cmd, args, options);
  };
  const { user, onCheckStatus, onClose } = renderFlow();
  const confirm = await screen.findByRole('dialog', {
    name: "Roll back application 'web-prod' to revision 'v1.2.2'",
  });
  await user.click(within(confirm).getByRole('button', { name: 'Roll back' }));
  // The inner confirm closes itself after the run; exactly one dialog is left — the receipt.
  await screen.findByText(/patch requested — the server accepted the targetRevision change/);
  const dialogs = screen.getAllByRole('dialog');
  expect(dialogs.length).toBe(1);
  expect(
    within(dialogs[0] as HTMLElement).getByRole('table', { name: 'Rollback receipt' }).textContent,
  ).toContain('from v1.2.3 → to v1.2.2 (requested)');
  expect(
    within(dialogs[0] as HTMLElement).getByText(
      /patch requested — the server accepted the targetRevision change; Argo CD re-renders in its own reconcile cycle afterwards, and this is not a completed sync/,
    ),
  ).toBeDefined();
  expect(screen.queryByText('Git revision v1.2.3 → v1.2.2')).toBeNull();
  expect(onClose).not.toHaveBeenCalled();
  // The one acknowledged way on: the host's read-only status re-read — never a re-execute.
  await user.click(screen.getByRole('button', { name: 'Check status' }));
  expect(onCheckStatus).toHaveBeenCalledTimes(1);
  expect(onCheckStatus).toHaveBeenCalledWith(null);
  expect(onClose).not.toHaveBeenCalled();
  await settleIpc();
  // Exactly ONE prepare and ONE execute the whole journey, and the held plan was never
  // discarded before it ran: the other discards retire finished read/run records, which is
  // normal, and no second write exists anywhere on the wire.
  const executes = calls.filter((entry) => entry.cmd === 'op_execute');
  expect(executes.length).toBe(1);
  const planId = Number(executes[0]?.args?.opId);
  expect(Number.isFinite(planId)).toBe(true);
  const executeAt = calls.findIndex((entry) => entry.cmd === 'op_execute');
  const discardsBefore = calls
    .slice(0, executeAt)
    .filter((entry) => entry.cmd === 'op_discard')
    .map((entry) => Number(entry.args?.opId));
  expect(discardsBefore).not.toContain(planId);
  const wire = calls.map((entry) => entry.cmd);
  expect(wire.filter((cmd) => cmd === 'op_start_app_rollback_prepare').length).toBe(1);
});

test('confirmed pin: the receipt names its workload, and Check status selects it from an unpicked page', async () => {
  const { user, onCheckStatus } = renderFlow({
    ask: ask({ scope: { scope: 'workload', workload: 'web' } }),
  });
  const confirm = await screen.findByRole('dialog', {
    name: "Roll back workload 'web' of application 'web-prod' to a pinned digest",
  });
  expect(confirm.textContent).toContain('stops following its tag until Unpin');
  await user.click(within(confirm).getByRole('button', { name: 'Roll back' }));
  await screen.findByText(/pin placed — the server accepted the pin annotations/);
  const receipt = screen.getByRole('table', { name: 'Rollback receipt' });
  expect(receipt.textContent).toContain('web (namespace web)');
  expect(receipt.textContent).toContain(
    'from registry.example/web:1.4.0 → pinned registry.example/web@sha256:aaaa1111',
  );
  // Even where the card began unpicked, Check status selects the receipt's own workload.
  await user.click(screen.getByRole('button', { name: 'Check status' }));
  expect(onCheckStatus).toHaveBeenCalledWith('web');
});

test('an unknown patch stays an explicit no-verdict, and Check status is the one way on', async () => {
  const inner = heldRollbackPlan({
    rollback: 'git_revision',
    application: 'web-prod',
    from: 'v1.2.3',
    to: 'v1.2.2',
    at: '2026-11-29T12:00:00Z',
    patch: { patch: 'unknown' },
  } as unknown as JsonValue);
  const { user, onCheckStatus } = renderFlow({ prepare: readyPrepare(inner) });
  const confirm = await screen.findByRole('dialog', {
    name: "Roll back application 'web-prod' to revision 'v1.2.2'",
  });
  await user.click(within(confirm).getByRole('button', { name: 'Roll back' }));
  await screen.findByText(
    /The rollback of web-prod \(v1.2.3 → v1.2.2\) ended without an accepted patch/,
  );
  expect(screen.getByText('Not a completed sync')).toBeDefined();
  expect(
    screen.getByText(
      'no verdict — whether the patch landed is not known; Check status reads the registration',
    ),
  ).toBeDefined();
  await user.click(screen.getByRole('button', { name: 'Check status' }));
  expect(onCheckStatus).toHaveBeenCalledTimes(1);
});

test('a refused execute (the registration changed under the review) claims nothing was executed', async () => {
  const inner = heldRollbackPlan({
    rollback: 'refused',
    why: { refused: 'no_longer_as_reviewed', about: 'web-prod' },
  } as unknown as JsonValue);
  const { user, onCheckStatus } = renderFlow({ prepare: readyPrepare(inner) });
  const confirm = await screen.findByRole('dialog', {
    name: "Roll back application 'web-prod' to revision 'v1.2.2'",
  });
  await user.click(within(confirm).getByRole('button', { name: 'Roll back' }));
  await screen.findByText(
    /no longer reads as it was reviewed — “web-prod” changed\. Nothing was executed/,
  );
  expect(screen.getByText('Nothing was written')).toBeDefined();
  expect(screen.queryByRole('table', { name: 'Rollback receipt' })).toBeNull();
  await user.click(screen.getByRole('button', { name: 'Check status' }));
  expect(onCheckStatus).toHaveBeenCalledTimes(1);
});

test('a truncated result renders unreadable — no success, no receipt table', async () => {
  const inner = heldRollbackPlan({
    rollback: 'git_revision',
    application: 'web-prod',
    from: 'v1.2.3',
    to: 'v1.2.2',
  } as unknown as JsonValue);
  const { user, onCheckStatus } = renderFlow({ prepare: readyPrepare(inner) });
  const confirm = await screen.findByRole('dialog', {
    name: "Roll back application 'web-prod' to revision 'v1.2.2'",
  });
  await user.click(within(confirm).getByRole('button', { name: 'Roll back' }));
  await screen.findByText(/its result was not the rollback’s typed answer/);
  expect(screen.getByText('Nothing is claimed')).toBeDefined();
  expect(screen.queryByRole('table', { name: 'Rollback receipt' })).toBeNull();
  expect(screen.queryByText(/patch requested/)).toBeNull();
  await user.click(screen.getByRole('button', { name: 'Check status' }));
  expect(onCheckStatus).toHaveBeenCalledTimes(1);
});

test('a run cancelled before it reported keeps the failure up past the settled close', async () => {
  const inner = mockOps().registerPlan(
    {
      class: 'bounded',
      title: "Roll back application 'web-prod' to revision 'v1.2.2'",
      target: 'prod-eu',
      changes: [],
    },
    {
      end: () => ({
        error: {
          code: CORE_ERROR_CODES.OP_CANCELLED,
          message: 'the run was cancelled',
          help: null,
          causes: [],
          fields: {},
        },
      }),
    },
  );
  const { user, onCheckStatus, onClose } = renderFlow({ prepare: readyPrepare(inner) });
  const confirm = await screen.findByRole('dialog', {
    name: "Roll back application 'web-prod' to revision 'v1.2.2'",
  });
  await user.click(within(confirm).getByRole('button', { name: 'Roll back' }));
  // The run's end carried no receipt: what the server accepted is not known, nothing retried.
  await screen.findByText(/cancelled before it reported its receipt/);
  expect(
    screen.getByText(/Check status reads the registration — nothing is retried/),
  ).toBeDefined();
  expect(onClose).not.toHaveBeenCalled();
  await user.click(screen.getByRole('button', { name: 'Check status' }));
  expect(onCheckStatus).toHaveBeenCalledTimes(1);
});

test('a Git-managed pin is refused in its own words, before any confirm exists', async () => {
  const prepare = refusedPrepare({ why: 'git_owned_pin', workload: 'web' });
  const { user, onClose } = renderFlow({
    ask: ask({ scope: { scope: 'workload', workload: 'web' } }),
    prepare,
  });
  await screen.findByText(/declares its image pin in its own manifest/);
  expect(screen.getByText(/the next sync would revert this pin/)).toBeDefined();
  expect(screen.queryByRole('button', { name: 'Roll back' })).toBeNull();
  await user.click(screen.getByRole('button', { name: 'Back' }));
  await waitFor(() => expect(onClose).toHaveBeenCalledTimes(1));
});

test('outcomeOf: a result that is not the typed answer claims nothing', () => {
  expect(outcomeOf({ rollback: 'git_revision' }).rollback).toBe('unreadable');
  expect(
    outcomeOf({ rollback: 'git_revision', application: 'w', from: 'a', to: 'b' }).rollback,
  ).toBe('unreadable');
  expect(
    outcomeOf({
      rollback: 'image_pin',
      application: 'w',
      workload: 'web',
      namespace: 'web',
      current: 'c',
      reference: 'r',
      at: 't',
      pin: { pin: 'refused' },
    }).rollback,
  ).toBe('unreadable');
  expect(outcomeOf({ rollback: 'refused', why: { refused: 'review_refused' } }).rollback).toBe(
    'unreadable',
  );
  expect(
    outcomeOf({ rollback: 'refused', why: { refused: 'no_longer_as_reviewed' } }).rollback,
  ).toBe('unreadable');
  expect(outcomeOf({ restarted: 'applied' } as unknown as JsonValue).rollback).toBe('unreadable');
  expect(outcomeOf(null).rollback).toBe('unreadable');
});
