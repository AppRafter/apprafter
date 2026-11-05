// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Live data rows as the actual SettingsDialog mounts them (WI-824). Mounted-component /
// IPC-boundary evidence, not native GUI: the real dialog — its real useSettings serialized
// optimistic ledger and useSaveSettings, its real useWindowVisibility subscription — over the
// Tauri mockIPC boundary, with visibility snapshots driven along the real event wire by
// startWindowVisibility + emit(WINDOW_VISIBILITY). Browserproof only: no native GUI acceptance
// is inferred from any of this.
import { afterEach, beforeEach, describe, expect, mock, test } from 'bun:test';
import { QueryClientProvider } from '@tanstack/react-query';
import { emit } from '@tauri-apps/api/event';
import { clearMocks, mockIPC, mockWindows } from '@tauri-apps/api/mocks';
import { act, cleanup, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { ToastProvider, ToastViewport } from '../components/Toast';
import { DESKTOP_ERROR_CODES } from '../ipc/generated/errors';
import { WINDOW_VISIBILITY } from '../ipc/generated/events';
import type { Settings } from '../ipc/generated/Settings';
import type { WindowVisibility } from '../ipc/generated/WindowVisibility';
import { PlatformContext } from '../state/platform';
import { createQueryClient } from '../state/queryClient';
import { resetWindowVisibility, startWindowVisibility } from '../state/windowVisibility';
import { appInfo, settings } from '../test/fixtures';
import { whoamiReport } from '../test/flows';
import { settleIpc, until } from '../test/settle';
import { SettingsDialog } from './SettingsDialog';

const MINIMIZE_UNKNOWN = 'Whether this desktop reports minimized windows is not known.';
const PAUSE_ROW = 'Pause when minimized';

let stored: Settings;
let refuse: boolean;
let stopVisibility: (() => void) | null = null;
let sets: Settings[];

const refusal = {
  code: DESKTOP_ERROR_CODES.AUTH_UNAVAILABLE,
  message: 'No system authentication.',
  help: null,
  causes: [],
  fields: {},
};

beforeEach(() => {
  stored = settings();
  refuse = false;
  stopVisibility = null;
  sets = [];
  resetWindowVisibility();
  mockWindows('main');
  mockIPC(
    (cmd, args) => {
      if (cmd === 'app_info') return appInfo();
      if (cmd === 'settings_get') return stored;
      if (cmd === 'whoami') return whoamiReport({ status: 'skipped', reason: 'no_ping' });
      if (cmd === 'settings_set') {
        if (refuse) return Promise.reject(refusal);
        stored = (args as { settings: Settings }).settings;
        sets.push(stored);
        return stored;
      }
      return null;
    },
    { shouldMockEvents: true },
  );
});

afterEach(async () => {
  cleanup();
  stopVisibility?.();
  stopVisibility = null;
  await settleIpc();
  clearMocks();
});

/** The app-lifetime visibility listener, as the shell's host starts it; stopped in afterEach. */
async function listenVisibility(): Promise<void> {
  let registered = false;
  stopVisibility = startWindowVisibility(() => {
    registered = true;
  });
  await until('the visibility listener is registered', () => registered);
}

async function report(visibility: WindowVisibility): Promise<void> {
  await act(async () => {
    await emit(WINDOW_VISIBILITY, visibility);
  });
}

/** The actual dialog, its real hooks, the mockIPC boundary as the only Rust. */
async function open() {
  render(
    <QueryClientProvider client={createQueryClient()}>
      <PlatformContext value={appInfo()}>
        <ToastProvider>
          <SettingsDialog onClose={mock()} onSecurity={mock()} />
          <ToastViewport />
        </ToastProvider>
      </PlatformContext>
    </QueryClientProvider>,
  );
  await screen.findByRole('radiogroup', { name: 'Theme' });
  return userEvent.setup();
}

const pause = () => screen.getByRole('switch', { name: PAUSE_ROW }) as HTMLButtonElement;

describe('SettingsDialog live data (mounted, IPC boundary)', () => {
  test('a refresh choice saves the whole settings and is there after a remount', async () => {
    const user = await open();
    await user.click(screen.getByRole('radio', { name: '30 s' }));
    // settings_set carries the whole object: the refresh plus every prior setting.
    expect(sets).toEqual([settings({ refresh: '30' })]);
    cleanup();
    // A fresh dialog and client read Rust again: the answer includes the saved refresh.
    await open();
    expect(screen.getByRole('radio', { name: '30 s' }).getAttribute('aria-checked')).toBe('true');
    expect(pause().getAttribute('aria-checked')).toBe('true');
    expect(sets).toHaveLength(1);
  });

  test('a refused pause choice rolls back the visible switch and explains why', async () => {
    refuse = true;
    await listenVisibility();
    await report({ visible: true, minimized: false });
    const user = await open();
    expect(pause().disabled).toBe(false);
    await user.click(pause());
    await waitFor(() =>
      expect(screen.getByRole('status').textContent).toContain('No system authentication.'),
    );
    // The visible choice is back to what Rust holds; nothing reached it.
    expect(pause().getAttribute('aria-checked')).toBe('true');
    expect(sets).toEqual([]);
  });

  test('no snapshot, then minimized:null: pause stays unknown and disabled, saving nothing', async () => {
    const user = await open();
    // No native snapshot yet: unknown, never inferred from the OS or the visible flag.
    expect(pause().disabled).toBe(true);
    expect(screen.getByText(MINIMIZE_UNKNOWN)).toBeDefined();
    await listenVisibility();
    await report({ visible: true, minimized: null });
    expect(pause().disabled).toBe(true);
    expect(screen.getByText(MINIMIZE_UNKNOWN)).toBeDefined();
    await user.click(pause());
    expect(sets).toEqual([]);
  });

  test('minimized:false reports and the pause row saves its choice', async () => {
    await listenVisibility();
    await report({ visible: true, minimized: false });
    const user = await open();
    expect(pause().disabled).toBe(false);
    expect((pause().closest('.row') as HTMLElement).textContent).toContain(
      'the notifier keeps checking every 60 s, also while AppRafter is locked',
    );
    await user.click(pause());
    await waitFor(() => expect(sets.at(-1)?.pauseHidden).toBe(false));
    expect(sets).toEqual([settings({ pauseHidden: false })]);
  });
});
