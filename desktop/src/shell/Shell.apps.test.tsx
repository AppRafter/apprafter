// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Applications route in the actual App (WI-1054): the real ShellTab — owner, scope,
// sidebar dispatch, LockGate, native visibility — over the real typed API and the browser
// IPC mock. What these tests prove that the screen's and state layers' tests cannot: the
// apps section mounts the real read for the SHOWN tab's target (the invoke names it), the
// read ids come from the window's ONE app-unique allocator (no second pool — no id ever
// repeats across reads), a section leave cancels the in-flight read once, Refresh re-reads
// the same target, and another target's Applications answers its own honest empty — never
// the first target's rows. Browserproof only, as Shell.reads.test.tsx is.
import { afterEach, beforeEach, describe, expect, test } from 'bun:test';
import { emit } from '@tauri-apps/api/event';
import { clearMocks } from '@tauri-apps/api/mocks';
import { act, cleanup, render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { App } from '../App';
import { WINDOW_VISIBILITY } from '../ipc/generated/events';
import type { WindowVisibility } from '../ipc/generated/WindowVisibility';
import { installMockIpc } from '../ipc/mock';
import { mockD5 } from '../ipc/mock/d5';
import { resetOperations } from '../ipc/operations';
import { resetAppReadIds } from '../state/shellTabs';
import { resetWindowVisibility } from '../state/windowVisibility';
import { settleIpc, until } from '../test/settle';

const calls: { cmd: string; args: Record<string, unknown> | null }[] = [];

/** Records every invoke after the mock installed, with its args (the reads name a target). */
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
const appListTargets = (): string[] =>
  calls
    .filter((entry) => entry.cmd === 'app_list')
    .map((entry) => String(entry.args?.target ?? ''));

async function setVisible(visible: boolean, minimized: boolean | null = null): Promise<void> {
  await act(async () => {
    await emit(WINDOW_VISIBILITY, { visible, minimized } satisfies WindowVisibility);
  });
}

beforeEach(() => {
  resetWindowVisibility();
  resetAppReadIds();
  calls.length = 0;
  installMockIpc({ opDelayMs: 0 });
  interceptInvoke();
});

afterEach(async () => {
  cleanup();
  await settleIpc();
  resetWindowVisibility();
  resetOperations();
  clearMocks();
});

/** The real app, from its lock screen to the unlocked Targets view. */
async function boot() {
  render(<App />);
  await screen.findByRole('heading', { name: 'AppRafter is locked' });
  const user = userEvent.setup();
  await user.click(screen.getByRole('button', { name: 'Unlock' }));
  await screen.findByRole('heading', { level: 1, name: 'Open a cluster' });
  return user;
}

async function openTab(user: ReturnType<typeof userEvent.setup>, name: string) {
  await user.click(screen.getByRole('button', { name: `Open ${name}` }));
  expect(screen.getByRole('tab', { name }).getAttribute('aria-selected')).toBe('true');
  await screen.findByRole('heading', { level: 1, name: 'Overview' });
}

describe('the Applications route in the actual App (WI-1054)', () => {
  test('the shown tab’s target is the read’s target, and the rows are that target’s', async () => {
    const user = await boot();
    await openTab(user, 'prod-eu');
    await setVisible(true);
    await user.click(screen.getByRole('button', { name: 'Applications' }));
    await until('the apps read rides the shown tab', () => count('app_list') >= 1);
    await settleIpc();
    expect(appListTargets()).toEqual(['prod-eu']);
    // prod-eu's genuine demo rows, in list order.
    expect(await screen.findByRole('table', { name: 'Applications' })).toBeDefined();
    expect(screen.getByText('web-prod')).toBeDefined();
    expect(screen.getByText('api-prod')).toBeDefined();
    expect(screen.getByText('docs-prod')).toBeDefined();
    // The pin the fold carries is surfaced on the very row that hides it.
    expect(screen.getByText('Degraded 1/3 · 1 pinned')).toBeDefined();
    // ONE allocator: no read id ever repeats across the reads this window has made.
    const ids = mockD5().trace.map((entry) => entry.id);
    expect(new Set(ids).size).toBe(ids.length);
  });

  test('Refresh re-reads the same target through the same allocator', async () => {
    const user = await boot();
    await openTab(user, 'prod-eu');
    await setVisible(true);
    await user.click(screen.getByRole('button', { name: 'Applications' }));
    await screen.findByRole('table', { name: 'Applications' });
    const before = count('app_list');
    await user.click(screen.getByRole('button', { name: 'Refresh' }));
    await until('the manual refresh starts another read', () => count('app_list') >= before + 1);
    await settleIpc();
    expect(appListTargets().every((target) => target === 'prod-eu')).toBe(true);
    const ids = mockD5().trace.map((entry) => entry.id);
    expect(new Set(ids).size).toBe(ids.length);
  });

  test('another target’s Applications is its own honest empty — never the first target’s rows', async () => {
    const user = await boot();
    await openTab(user, 'prod-eu');
    await setVisible(true);
    await user.click(screen.getByRole('button', { name: 'Applications' }));
    await screen.findByRole('table', { name: 'Applications' });
    // A second tab for a target the demo cluster manages no registrations for.
    await user.click(screen.getByRole('button', { name: /^Targets/ }));
    await user.click(await screen.findByRole('button', { name: 'Open staging' }));
    await user.click(screen.getByRole('button', { name: 'Applications' }));
    await until('staging’s own read answers', () => appListTargets().includes('staging'));
    await settleIpc();
    expect(
      await screen.findByRole('heading', {
        name: "No apprafter-managed Applications in AppProject 'apps'",
      }),
    ).toBeDefined();
    // The hidden prod-eu tab keeps its DOM (the Activity's cached view), so the honest
    // checks are role queries: the shown page has no Applications table and no row cells.
    expect(screen.queryByRole('table', { name: 'Applications' })).toBeNull();
    expect(screen.queryByRole('cell', { name: 'web-prod' })).toBeNull();
    expect(screen.queryByRole('cell', { name: 'api-prod' })).toBeNull();
    // Back on prod-eu's tab: its own rows, its own section — never staging's empty.
    await user.click(screen.getByRole('tab', { name: 'prod-eu' }));
    expect(await screen.findByRole('heading', { level: 1, name: 'Applications' })).toBeDefined();
    expect(await screen.findByRole('cell', { name: 'web-prod' })).toBeDefined();
    expect(screen.queryByRole('heading', { name: /No apprafter-managed Applications/ })).toBeNull();
  });

  test('leaving the section cancels the held read once, through the existing read_cancel', async () => {
    // Reinstall with the apps kind held: the read stays pending until something cancels it.
    installMockIpc({ opDelayMs: 0, holdReads: ['apps'] });
    interceptInvoke();
    const user = await boot();
    await openTab(user, 'prod-eu');
    await setVisible(true);
    await user.click(screen.getByRole('button', { name: 'Applications' }));
    await until('the apps read is held', () => count('app_list') === 1);
    await settleIpc();
    expect(mockD5().trace.some((entry) => entry.kind === 'read-cancel')).toBe(false);
    await user.click(screen.getByRole('button', { name: 'Overview' }));
    await until('the held read cancels on the section leave', () =>
      mockD5().trace.some((entry) => entry.kind === 'read-cancel'),
    );
    const cancelled = mockD5().trace.find((entry) => entry.kind === 'read-cancel')?.id;
    expect(cancelled).toBe(mockD5().trace.find((entry) => entry.kind === 'apps')?.id);
    await settleIpc();
    expect(mockD5().trace.filter((entry) => entry.kind === 'read-cancel').length).toBe(1);
  });
});
