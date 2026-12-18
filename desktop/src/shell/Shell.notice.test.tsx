// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The frozen NAVIGATE{target,section} event (WI-986) wired into the real unlocked Shell under
// the real LockGate, over the browser IPC mock's own event bus: a navigation to B while A is
// shown selects B's own tab — reusing it when it is open, opening it once when it is not — at
// the asked section; while locked, and after teardown, the retired listener neither navigates
// nor leaks target content. The event arrives through the actual `emit` mechanism the page
// listens with, and the route is the Inbox's own open (WI-815), so the reuse/new-tab facts a
// row click has are the same facts a native approval has. This fixture proves the frontend
// half only: the native producer and the OS click itself stay WI-983's.
import { afterEach, beforeEach, describe, expect, test } from 'bun:test';
import { QueryClientProvider } from '@tanstack/react-query';
import { emit } from '@tauri-apps/api/event';
import { clearMocks } from '@tauri-apps/api/mocks';
import { act, cleanup, render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { ToastProvider } from '../components/Toast';
import { resetEndedAway } from '../ipc/away';
import { NAVIGATE } from '../ipc/generated/events';
import type { Navigate } from '../ipc/generated/Navigate';
import type { NavigationSection } from '../ipc/generated/NavigationSection';
import { installMockIpc } from '../ipc/mock';
import { resetOperations } from '../ipc/operations';
import { PlatformContext } from '../state/platform';
import { createQueryClient } from '../state/queryClient';
import { appInfo } from '../test/fixtures';
import { settleIpc } from '../test/settle';
import { LockGate } from './LockGate';
import { Shell } from './Shell';

describe('Shell, the NAVIGATE event routed into the unlocked shell (WI-986)', () => {
  beforeEach(() => {
    installMockIpc({ opDelayMs: 0 });
  });

  afterEach(async () => {
    cleanup();
    await settleIpc();
    resetOperations();
    resetEndedAway();
    clearMocks();
  });

  /** The app starts locked; the OS route unlocks without asking anyone. */
  async function unlock() {
    render(
      <QueryClientProvider client={createQueryClient()}>
        <PlatformContext value={appInfo()}>
          <LockGate>
            <ToastProvider>
              <Shell />
            </ToastProvider>
          </LockGate>
        </PlatformContext>
      </QueryClientProvider>,
    );
    const user = userEvent.setup();
    await screen.findByRole('heading', { name: 'AppRafter is locked' });
    await user.click(screen.getByRole('button', { name: 'Unlock' }));
    return user;
  }

  /** The event the shell listens for, through the mock's real event bus. */
  const navigate = (target: string, section: NavigationSection) =>
    act(async () => {
      await emit(NAVIGATE, { target, section } satisfies Navigate);
    });

  test('B open but A shown: the event selects B at the asked section, reusing its tab', async () => {
    const user = await unlock();
    await user.click(await screen.findByRole('button', { name: 'Open prod-eu' }));
    await user.click(screen.getByRole('button', { name: 'Open a cluster' }));
    await user.click(await screen.findByRole('button', { name: 'Open staging' }));
    await user.click(screen.getByRole('tab', { name: 'prod-eu' }));
    expect(screen.getAllByRole('tab')).toHaveLength(2);
    await navigate('staging', 'approvals');
    expect(screen.getByRole('tab', { name: 'staging' }).getAttribute('aria-selected')).toBe('true');
    expect(screen.getByRole('heading', { level: 1, name: 'Approvals' })).toBeDefined();
    // The tab was B's own, not a second one; A's tab stays.
    expect(screen.getAllByRole('tab')).toHaveLength(2);
    expect(screen.getByRole('tab', { name: 'prod-eu' })).toBeDefined();
  });

  test('B not open: the event opens it once, and a repeat adds no duplicate', async () => {
    const user = await unlock();
    await user.click(await screen.findByRole('button', { name: 'Open prod-eu' }));
    expect(screen.getAllByRole('tab')).toHaveLength(1);
    await navigate('staging', 'approvals');
    expect(screen.getByRole('tab', { name: 'staging' }).getAttribute('aria-selected')).toBe('true');
    expect(screen.getByRole('heading', { level: 1, name: 'Approvals' })).toBeDefined();
    expect(screen.getAllByRole('tab')).toHaveLength(2);
    await navigate('staging', 'approvals');
    expect(screen.getAllByRole('tab')).toHaveLength(2);
    expect(screen.getByRole('heading', { level: 1, name: 'Approvals' })).toBeDefined();
  });

  test('while locked the retired listener cannot navigate; the next unlock remembers nothing', async () => {
    const user = await unlock();
    await user.click(await screen.findByRole('button', { name: 'Open prod-eu' }));
    await user.click(screen.getByRole('button', { name: 'Lock Ctrl+L' }));
    await screen.findByRole('heading', { name: 'AppRafter is locked' });
    await settleIpc(); // the shell's unlisten has landed: nothing of it listens anymore
    await navigate('staging', 'approvals');
    expect(screen.getByRole('heading', { name: 'AppRafter is locked' })).toBeDefined();
    expect(screen.queryByRole('tab', { name: 'staging' })).toBeNull();
    expect(screen.queryByRole('heading', { level: 1, name: 'Approvals' })).toBeNull();
    // The lock screen shows no target content; the fresh unlock mounts a fresh shell.
    await user.click(screen.getByRole('button', { name: 'Unlock' }));
    expect(await screen.findByRole('heading', { name: 'Open a cluster' })).toBeDefined();
    expect(screen.queryAllByRole('tab')).toHaveLength(0);
    expect(screen.queryByRole('heading', { level: 1, name: 'Approvals' })).toBeNull();
  });

  test('after teardown the old listener cannot navigate or leak target content', async () => {
    const user = await unlock();
    await user.click(await screen.findByRole('button', { name: 'Open prod-eu' }));
    await user.click(screen.getByRole('button', { name: 'Open a cluster' }));
    await user.click(await screen.findByRole('button', { name: 'Open staging' }));
    cleanup();
    await settleIpc(); // the unlisten has landed in the mock's own bus
    await navigate('staging', 'approvals');
    expect(document.querySelector('.app')).toBeNull();
    expect(screen.queryByRole('heading', { level: 1, name: 'Approvals' })).toBeNull();
    // A fresh mount hears nothing of the torn-down shell's event: no tab, no section, no leak.
    // The mock's lock state is already off here (this install's unlock), so the fresh shell
    // shows directly: its session state is its own, empty.
    render(
      <QueryClientProvider client={createQueryClient()}>
        <PlatformContext value={appInfo()}>
          <LockGate>
            <ToastProvider>
              <Shell />
            </ToastProvider>
          </LockGate>
        </PlatformContext>
      </QueryClientProvider>,
    );
    expect(await screen.findByRole('heading', { name: 'Open a cluster' })).toBeDefined();
    expect(screen.queryAllByRole('tab')).toHaveLength(0);
    expect(screen.queryByRole('heading', { level: 1, name: 'Approvals' })).toBeNull();
  });
});
