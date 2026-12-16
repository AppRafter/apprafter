// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Applications host's actual navigation (WI-1161): the REAL AppsScreenHost over the
// real typed API and the browser IPC mock — what the screen's and state layers' tests
// cannot prove: a sibling row's click is the host's own open-state change to THAT exact
// registration on the SAME target and the SAME read scope (the app_status invoke names
// all three), the drill-in it opens reads the sibling's own recorded facts (its own Argo
// health verdict, its project), and a workload pick is that workload's exact name on one
// read — no second read riding the navigation.
import { afterEach, beforeEach, describe, expect, test } from 'bun:test';
import { emit } from '@tauri-apps/api/event';
import { clearMocks } from '@tauri-apps/api/mocks';
import { act, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import * as api from '../../ipc/api';
import { uiErrorOf } from '../../ipc/api';
import { WINDOW_VISIBILITY } from '../../ipc/generated/events';
import type { ReadId } from '../../ipc/generated/ReadId';
import type { WindowVisibility } from '../../ipc/generated/WindowVisibility';
import { sessionScope } from '../../ipc/lifecycle';
import { installMockIpc } from '../../ipc/mock';
import { resetOperations } from '../../ipc/operations';
import { resetWindowVisibility, startWindowVisibility } from '../../state/windowVisibility';
import { renderScreen } from '../../test/screens';
import { settleIpc, until } from '../../test/settle';
import { createReadTabPreviewOwner } from '../readTab/ReadTabPreview';
import { type AppNavigationTarget, AppsScreenHost } from './AppsScreenHost';

const calls: { cmd: string; args: Record<string, unknown> | null }[] = [];

/** Records every invoke after the mock installed, with its args. */
function interceptInvoke(): void {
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
}

const count = (cmd: string) => calls.filter((entry) => entry.cmd === cmd).length;
/** Every app status ask's exact selector triple, in order — the identity the wire saw. */
const appStatusSelectors = (): [string, string, unknown][] =>
  calls
    .filter((entry) => entry.cmd === 'app_status')
    .map((entry) => [
      String(entry.args?.target ?? ''),
      String(entry.args?.registration ?? ''),
      entry.args?.workload,
    ]);

async function setVisible(visible: boolean): Promise<void> {
  await act(async () => {
    await emit(WINDOW_VISIBILITY, { visible, minimized: null } satisfies WindowVisibility);
  });
}

function mountHost(
  initialTarget?: (AppNavigationTarget & { readonly nonce: number }) | null,
  onConsumeInitialTarget?: () => void,
): void {
  let nextId = 1;
  const owner = createReadTabPreviewOwner({
    scope: sessionScope(),
    target: 'prod-eu',
    api: {
      clusterStatus: api.clusterStatus,
      clusterTop: api.clusterTop,
      platformShow: api.platformShow,
      readCancel: api.readCancel,
      opStartNodeStatus: (() => new Promise<never>(() => {})) as never,
    },
    nextReadId: () => nextId++ as ReadId,
    errorOf: uiErrorOf,
    onCancelError: () => {},
    onCleanupError: () => {},
    receiptNow: () => 1_700_000_000_000,
  });
  renderScreen(
    <AppsScreenHost
      owner={owner}
      live
      onLiveChange={() => {}}
      onOpenTarget={() => {}}
      onSecurity={() => {}}
      blocked={false}
      initialTarget={initialTarget}
      onConsumeInitialTarget={onConsumeInitialTarget}
    />,
  );
}

let stopVisibility: (() => void) | null = null;

beforeEach(async () => {
  calls.length = 0;
  resetWindowVisibility();
  installMockIpc({ opDelayMs: 0 });
  interceptInvoke();
  // The unlocked session the reads answer in — the commands are unlocked-only.
  await api.unlock();
  // The app's own visibility lifecycle, as the Shell hosts it above LockGate: the
  // listener must exist BEFORE the reveal event, or the gate stays unknown and no read
  // runs. The production startup and its disposer, nothing test-local.
  stopVisibility = startWindowVisibility();
});

afterEach(async () => {
  await settleIpc();
  stopVisibility?.();
  stopVisibility = null;
  resetWindowVisibility();
  resetOperations();
  clearMocks();
});

describe('the Applications host navigation (WI-1161)', () => {
  test(
    'a sibling click opens that exact name on the same target and the existing wide scope; ' +
      'a workload pick is its exact name on one read',
    async () => {
      mountHost();
      await setVisible(true);
      await userDriven();
    },
  );

  test('deep-links directly to registration+workload via initialTarget and consumes once', async () => {
    let consumed = 0;
    mountHost({ registration: 'api-prod', workload: 'api', nonce: 1 }, () => {
      consumed += 1;
    });
    await setVisible(true);
    await until('deep-link opens api-prod directly', () => count('app_status') >= 1);
    await settleIpc();
    expect(appStatusSelectors()).toEqual([['prod-eu', 'api-prod', 'api']]);
    expect(consumed).toBe(1);
    expect(await screen.findByRole('heading', { level: 1, name: 'api-prod' })).toBeDefined();
  });

  test('pre-filters the applications list when initialTarget carries only a workload name', async () => {
    mountHost({ workload: 'api', nonce: 2 });
    await setVisible(true);
    await until('list read answers', () => count('app_list') >= 1);
    await settleIpc();
    const filterInput = (await screen.findByLabelText('Filter by name')) as HTMLInputElement;
    expect(filterInput.value).toBe('api');
    expect(screen.getByRole('button', { name: 'api-prod' })).toBeDefined();
    expect(screen.queryByRole('button', { name: 'web-prod' }) === null).toBe(true);
  });
});

async function userDriven(): Promise<void> {
  const user = userEvent.setup();
  await until('the list read rides the host', () => count('app_list') >= 1);
  await settleIpc();
  await screen.findByRole('table', { name: 'Applications' });
  // Make the read scope WIDE first: whatever opens next must ride this scope.
  await user.click(screen.getByRole('button', { name: /Scope:/ }));
  await user.click(screen.getByRole('switch', { name: 'List every AppProject' }));
  await user.click(screen.getByRole('button', { name: 'Done' }));
  await until('the wider list re-read', () => count('app_list') >= 2);
  await settleIpc();
  // The prod row opens under that scope, and the whole-bundle overview answers.
  await user.click(screen.getByRole('button', { name: 'api-prod' }));
  await until('the drill-in names api-prod', () => count('app_status') === 1);
  await settleIpc();
  expect(appStatusSelectors()).toEqual([['prod-eu', 'api-prod', null]]);
  const overview = await screen.findByRole('table', {
    name: 'Workload overview (namespace api)',
  });
  // The crash-looping bucket beside the scaled-down ones: measured counts, visible.
  expect(within(overview).getByText('1/2')).toBeDefined();
  expect(within(overview).getAllByText('0/0').length).toBe(2);
  // A workload row is its exact ask: one new read, the same registration, that pick.
  const beforePick = count('app_status');
  await user.click(screen.getByRole('button', { name: 'Read api' }));
  await until('the pick is on the wire', () => count('app_status') === beforePick + 1);
  await settleIpc();
  expect(appStatusSelectors().at(-1)).toEqual(['prod-eu', 'api-prod', 'api']);
  // The sibling table lives in the History & Siblings tab: its OWN Argo verdict is Healthy
  // while its children fold Progressing — the row shows the OWN verdict, never the roll-up.
  await user.click(screen.getByRole('tab', { name: /History & Siblings/ }));
  const siblings = screen.getByRole('table', { name: 'Sibling registrations' });
  const stagingRow = within(siblings)
    .getByRole('button', { name: 'api-staging' })
    .closest('tr') as HTMLElement;
  expect(within(stagingRow).getByText('Healthy')).toBeDefined();
  expect(within(stagingRow).queryByText('Progressing')).toBeNull();
  expect(within(stagingRow).getByText('OutOfSync')).toBeDefined();
  // The sibling click: THAT exact registration, the SAME target and the SAME wide scope,
  // one read — and no other command rode the navigation.
  const beforeSibling = count('app_status');
  const commandsBefore = calls.length;
  await user.click(within(siblings).getByRole('button', { name: 'api-staging' }));
  await until(
    'the sibling drill-in names api-staging',
    () => count('app_status') === beforeSibling + 1,
  );
  await settleIpc();
  expect(appStatusSelectors().at(-1)).toEqual(['prod-eu', 'api-staging', null]);
  const siblingArgs = calls.filter((entry) => entry.cmd === 'app_status').at(-1)?.args as Record<
    string,
    unknown
  >;
  expect(siblingArgs.target).toBe('prod-eu');
  expect(siblingArgs.allProjects).toBe(true);
  expect(siblingArgs.allManaged).toBe(false);
  expect(calls.length - commandsBefore).toBe(1);
  // The sibling's own page: the project the demo recorded, and — a single-workload
  // drill-in — the overview explicitly not read (no bulk namespace facts).
  expect(await screen.findByRole('heading', { level: 1, name: 'api-staging' })).toBeDefined();
  const stagingFacts = await screen.findByLabelText('Registration facts of api-staging');
  expect(within(stagingFacts).getByText('apps')).toBeDefined();
  expect(
    screen.getByText(
      /No bundle overview was read: this registration was read for ONE exact workload/,
    ),
  ).toBeDefined();
}
