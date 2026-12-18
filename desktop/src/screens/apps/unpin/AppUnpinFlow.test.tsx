// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The mounted Unpin owner (WI-1125) over the integrated mock client, as the AppRollbackFlow
// tests mount theirs: the ask's mapping to the wire is asserted on the REAL call (the three
// choices and nothing beside them), the measured no-op (`already_unpinned`) and every
// refusal never present a runnable plan and never execute, the bounded confirm asks NO
// destructive gesture and NO typed name, a cancel retires the held review with zero writes
// (the held id discarded at its own moment; the finished read record's retirement is
// normal), a confirmed run's ONE receipt answers exactly as the write answered (a requested
// release is never a moved image; an unknown stays a no-verdict; a refusal claims nothing),
// and the result — or the failure — stays up past the confirm's own settled close. Check
// status is the one way on: the host's read-only re-read of the SAME child, never a resend,
// including after a no-op or a refusal.
import { afterEach, beforeEach, expect, mock, test } from 'bun:test';
import { Channel } from '@tauri-apps/api/core';
import { clearMocks } from '@tauri-apps/api/mocks';
import { cleanup, screen, waitFor, within } from '@testing-library/react';
import type { ReactNode } from 'react';
import * as api from '../../../ipc/api';
import type { AppUnpinForm } from '../../../ipc/generated/AppUnpinForm';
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
import type { AppUnpinAsk } from './AppUnpin';
import { AppUnpinFlow, outcomeOf } from './AppUnpinFlow';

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

const ask = (over: Partial<AppUnpinAsk> = {}): AppUnpinAsk => ({
  registration: 'api-prod',
  workload: 'api',
  ...over,
});

/** A real bounded plan in the same engine the page's confirm runs, answering `result`. */
const heldUnpinPlan = (result: JsonValue) =>
  mockOps().registerPlan(
    {
      class: 'bounded',
      title: "Un-pin workload 'api' of application 'api-prod'",
      target: 'prod-eu',
      changes: [
        {
          kind: 'Application',
          object: 'api',
          action: 'update',
          detail:
            'namespace api — held at ghcr.io/apprafter-demo/api@sha256:5f8a1c4e; releases the pin to follow its tag again',
        },
      ],
    },
    { end: () => ({ result }) },
  );

/** The prepare read the injected wire starts: one completed typed answer. */
const prepareOf = (end: () => { result: JsonValue }): ((form: AppUnpinForm) => Promise<number>) =>
  mock(
    (): Promise<number> =>
      Promise.resolve(mockOps().startRead('Un-pin workload · api', 'prod-eu', { end })),
  );

const renderFlow = (
  over: {
    readonly ask?: AppUnpinAsk;
    readonly prepare?: ((form: AppUnpinForm) => Promise<number>) | undefined;
    readonly target?: string;
  } = {},
) => {
  const onCheckStatus = mock();
  const onClose = mock();
  const node: ReactNode = (
    <AppUnpinFlow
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

const readyPrepare = (plan: ReturnType<typeof heldUnpinPlan>) =>
  prepareOf(() => ({ result: { prepare: 'ready', plan } as unknown as JsonValue }));

const refusedPrepare = (why: JsonValue) =>
  prepareOf(() => ({ result: { prepare: 'refused', why } as unknown as JsonValue }));

/** Every wire call of the journey, with its args — the wire is the fact here. */
const wireCalls = (): { cmd: string; args: Record<string, unknown> | null }[] => {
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
  return calls;
};

test('the ask maps to the wire exactly: the three choices and nothing beside them', async () => {
  const prepare = refusedPrepare({ why: 'invalid_name', name: 'api-prod' });
  const { user, onClose } = renderFlow({ prepare });
  // The typed refusal surfaces in its own words: the flow asked, the native side answered.
  await screen.findByText(/not a usable registration name/);
  expect(prepare).toHaveBeenCalledTimes(1);
  expect(prepare).toHaveBeenCalledWith({
    target: 'prod-eu',
    registration: 'api-prod',
    workload: 'api',
  });
  await user.click(screen.getByRole('button', { name: 'Back' }));
  await waitFor(() => expect(onClose).toHaveBeenCalledTimes(1));
});

test('AlreadyUnpinned is a measured no-op: no runnable plan, no execute, Check status never resends', async () => {
  const calls = wireCalls();
  // The demo's api-worker is MEASURED not pinned: the prepare answers already_unpinned.
  const { user, onCheckStatus } = renderFlow({ ask: ask({ workload: 'api-worker' }) });
  await screen.findByText(/was measured not pinned/);
  expect(screen.getByText(/there is no pin to release, and no plan was prepared/)).toBeDefined();
  expect(screen.getByText('Nothing was written')).toBeDefined();
  expect(screen.queryByRole('button', { name: 'Release the pin' })).toBeNull();
  expect(screen.queryByRole('table', { name: 'Unpin receipt' })).toBeNull();
  // The one acknowledged way on: the host's read-only re-read of the SAME child.
  await user.click(screen.getByRole('button', { name: 'Check status' }));
  expect(onCheckStatus).toHaveBeenCalledTimes(1);
  await settleIpc();
  expect(calls.filter((c) => c.cmd === 'op_start_app_unpin_prepare').length).toBe(1);
  expect(calls.filter((c) => c.cmd === 'op_execute')).toEqual([]);
});

test('the bounded confirm asks no typed name; cancel retires the held review with zero writes', async () => {
  const calls = wireCalls();
  const { user, onClose } = renderFlow();
  const confirm = await screen.findByRole('dialog', {
    name: "Un-pin workload 'api' of application 'api-prod'",
  });
  // Bounded: the dialog names the target and carries no destructive guard at all.
  expect(confirm.textContent).toContain('prod-eu');
  expect(within(confirm).queryByLabelText(/Type .* to confirm/)).toBeNull();
  // The row is the review's own: the held pin and the tag it follows again.
  expect(confirm.textContent).toContain('held at ghcr.io/apprafter-demo/api@sha256:');
  expect(confirm.textContent).toContain('may roll forward');
  await user.click(within(confirm).getByRole('button', { name: 'Cancel' }));
  await waitFor(() => expect(onClose).toHaveBeenCalledTimes(1));
  expect(screen.queryByText('Unpin receipt')).toBeNull();
  await settleIpc();
  // Zero writes: nothing ever executed, and exactly one discard retired the HELD plan —
  // beside the completed prepare read's own record, which runRead discards when it ends.
  const readId = Number(mockD5().trace.find((entry) => entry.kind === 'app-unpin-start')?.id);
  expect(Number.isFinite(readId)).toBe(true);
  expect(calls.filter((entry) => entry.cmd === 'op_execute')).toEqual([]);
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

test('confirmed release: the receipt is the requested release, and the result alone survives the settled close', async () => {
  const calls = wireCalls();
  const { user, onCheckStatus, onClose } = renderFlow();
  const confirm = await screen.findByRole('dialog', {
    name: "Un-pin workload 'api' of application 'api-prod'",
  });
  await user.click(within(confirm).getByRole('button', { name: 'Release the pin' }));
  // The inner confirm closes itself after the run; exactly one dialog is left — the receipt.
  await screen.findByText(/was accepted as a request/);
  expect(
    screen.getByText(
      /this receipt is not a completed rollout, and no image is claimed to have moved/,
    ),
  ).toBeDefined();
  const dialogs = screen.getAllByRole('dialog');
  expect(dialogs.length).toBe(1);
  expect(
    within(dialogs[0] as HTMLElement).getByRole('table', { name: 'Unpin receipt' }).textContent,
  ).toContain('api (namespace api)');
  expect(
    within(dialogs[0] as HTMLElement).getByText(
      /release requested — the server accepted the pin-manager ownership change/,
    ),
  ).toBeDefined();
  expect(onClose).not.toHaveBeenCalled();
  // The one acknowledged way on: the host's read-only status re-read — never a re-execute.
  await user.click(screen.getByRole('button', { name: 'Check status' }));
  expect(onCheckStatus).toHaveBeenCalledTimes(1);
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
  expect(wire.filter((cmd) => cmd === 'op_start_app_unpin_prepare').length).toBe(1);
});

test('an unknown release stays an explicit no-verdict, and Check status is the one way on', async () => {
  const inner = heldUnpinPlan({
    unpin: 'released',
    application: 'api-prod',
    workload: 'api',
    namespace: 'api',
    release: { release: 'unknown' },
  } as unknown as JsonValue);
  const { user, onCheckStatus } = renderFlow({ prepare: readyPrepare(inner) });
  const confirm = await screen.findByRole('dialog', {
    name: "Un-pin workload 'api' of application 'api-prod'",
  });
  await user.click(within(confirm).getByRole('button', { name: 'Release the pin' }));
  await screen.findByText(/ended without an accepted release/);
  expect(screen.getByText('Not an accepted release')).toBeDefined();
  expect(
    screen.getByText(
      'no verdict — whether the release landed is not known; Check status reads the workload',
    ),
  ).toBeDefined();
  await user.click(screen.getByRole('button', { name: 'Check status' }));
  expect(onCheckStatus).toHaveBeenCalledTimes(1);
});

test('a refused execute (the workload changed under the review) claims nothing was written', async () => {
  const inner = heldUnpinPlan({
    unpin: 'refused',
    why: { refused: 'no_longer_as_reviewed', about: 'api' },
  } as unknown as JsonValue);
  const { user, onCheckStatus } = renderFlow({ prepare: readyPrepare(inner) });
  const confirm = await screen.findByRole('dialog', {
    name: "Un-pin workload 'api' of application 'api-prod'",
  });
  await user.click(within(confirm).getByRole('button', { name: 'Release the pin' }));
  await screen.findByText(/no longer reads as it was reviewed — “api” changed/);
  expect(screen.getByText('Nothing was written')).toBeDefined();
  expect(screen.queryByRole('table', { name: 'Unpin receipt' })).toBeNull();
  await user.click(screen.getByRole('button', { name: 'Check status' }));
  expect(onCheckStatus).toHaveBeenCalledTimes(1);
});

test('a truncated result renders unreadable — no success, no receipt table', async () => {
  const inner = heldUnpinPlan({
    unpin: 'released',
    application: 'api-prod',
    workload: 'api',
  } as unknown as JsonValue);
  const { user, onCheckStatus } = renderFlow({ prepare: readyPrepare(inner) });
  const confirm = await screen.findByRole('dialog', {
    name: "Un-pin workload 'api' of application 'api-prod'",
  });
  await user.click(within(confirm).getByRole('button', { name: 'Release the pin' }));
  await screen.findByText(/was not the unpin’s typed answer/);
  expect(screen.getByText('Nothing is claimed')).toBeDefined();
  expect(screen.queryByRole('table', { name: 'Unpin receipt' })).toBeNull();
  expect(screen.queryByText(/release requested/)).toBeNull();
  await user.click(screen.getByRole('button', { name: 'Check status' }));
  expect(onCheckStatus).toHaveBeenCalledTimes(1);
});

test('a run cancelled before it reported keeps the failure up past the settled close', async () => {
  const inner = mockOps().registerPlan(
    {
      class: 'bounded',
      title: "Un-pin workload 'api' of application 'api-prod'",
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
    name: "Un-pin workload 'api' of application 'api-prod'",
  });
  await user.click(within(confirm).getByRole('button', { name: 'Release the pin' }));
  // The run's end carried no receipt: what the server accepted is not known, nothing retried.
  await screen.findByText(/cancelled before it reported its receipt/);
  expect(screen.getByText(/Check status reads the workload — nothing is retried/)).toBeDefined();
  expect(onClose).not.toHaveBeenCalled();
  await user.click(screen.getByRole('button', { name: 'Check status' }));
  expect(onCheckStatus).toHaveBeenCalledTimes(1);
});

test('a Git-managed pin is refused in its own words, before any confirm exists', async () => {
  const prepare = refusedPrepare({ why: 'git_owned_pin', workload: 'api' });
  const { user, onClose } = renderFlow({ prepare });
  await screen.findByText(/declares its image in its own manifest/);
  expect(screen.getByText(/the next sync would re-pin it/)).toBeDefined();
  expect(screen.queryByRole('button', { name: 'Release the pin' })).toBeNull();
  await user.click(screen.getByRole('button', { name: 'Back' }));
  await waitFor(() => expect(onClose).toHaveBeenCalledTimes(1));
});

test('outcomeOf: a result that is not the typed answer claims nothing', () => {
  expect(outcomeOf({ unpin: 'released' }).unpin).toBe('unreadable');
  expect(
    outcomeOf({
      unpin: 'released',
      application: 'w',
      workload: 'api',
      namespace: 'api',
      release: { release: 'banana' },
    }).unpin,
  ).toBe('unreadable');
  expect(
    outcomeOf({
      unpin: 'released',
      application: 'w',
      workload: 'api',
      namespace: 'api',
      release: { release: 'refused' },
    }).unpin,
  ).toBe('unreadable');
  expect(outcomeOf({ unpin: 'already_unpinned', application: 'w', workload: 'api' }).unpin).toBe(
    'unreadable',
  );
  expect(outcomeOf({ unpin: 'refused', why: { refused: 'review_refused' } }).unpin).toBe(
    'unreadable',
  );
  expect(outcomeOf({ unpin: 'refused', why: { refused: 'no_longer_as_reviewed' } }).unpin).toBe(
    'unreadable',
  );
  expect(
    outcomeOf({
      unpin: 'released',
      application: 'w',
      workload: 'api',
      namespace: 'api',
      release: { release: 'unknown' },
    }).unpin,
  ).toBe('released');
  expect(outcomeOf(null).unpin).toBe('unreadable');
});
