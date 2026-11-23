// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Settings › Notifications with the notice-permission port bound (WI-995): controlled mounted
// tests over the real dialog and the shared settings mutation, with a fake port at the
// presentation boundary — the dialog never touches the client, the real typed one is bound at
// PlatformGate and proven over actual IPC in App.test.tsx. Held to: the read refreshes on every
// open (an external authorization shows next open); quiet/unknown claim no grant and never ask;
// a failed read claims nothing; the switch's off→on asks only after the save actually succeeded,
// once, with no second app confirmation; a failed save, an already answered state and a
// duplicate gesture stay their hand; an unsupported read says the app cannot deliver here; and
// with no port the note is exactly the pre-WI-995 words.
import { afterEach, beforeEach, describe, expect, mock, test } from 'bun:test';
import { type QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks';
import { act, cleanup, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { ToastProvider } from '../components/Toast';
import type { AppInfo } from '../ipc/generated/AppInfo';
import { DESKTOP_ERROR_CODES } from '../ipc/generated/errors';
import type { Settings } from '../ipc/generated/Settings';
import {
  type NoticePermissionPort,
  NoticePermissionPortContext,
  type NoticePermissionRequestOutcome,
  type NoticePermissionState,
} from '../state/noticePermission';
import {
  NOTICE_PERMISSION_UNCHECKED,
  noticePermissionNote,
  settingsPermissionNote,
  staticPermissionNote,
} from '../state/noticePermissionCopy';
import { PlatformContext } from '../state/platform';
import { createQueryClient } from '../state/queryClient';
import { appInfo, settings } from '../test/fixtures';
import { whoamiReport } from '../test/flows';
import { settleIpc, until } from '../test/settle';
import { SettingsDialog } from './SettingsDialog';

let calls: { cmd: string; args: Record<string, unknown> }[];
let info: AppInfo;
let stored: Settings;
let refuseSaves: boolean;

beforeEach(() => {
  calls = [];
  info = appInfo({ os: 'macos' });
  stored = settings({ osNotify: false });
  refuseSaves = false;
  mockIPC((cmd, args) => {
    calls.push({ cmd, args: args as Record<string, unknown> });
    if (cmd === 'app_info') return info;
    if (cmd === 'settings_get') return stored;
    if (cmd === 'settings_set') {
      if (refuseSaves) {
        return Promise.reject({
          code: DESKTOP_ERROR_CODES.SETTINGS_IO,
          message: 'settings.json cannot be written',
          help: null,
          causes: [],
          fields: {},
        });
      }
      stored = (args as { settings: Settings }).settings;
      return stored;
    }
    if (cmd === 'whoami') return whoamiReport({ status: 'skipped', reason: 'no_ping' });
    return null;
  });
});

afterEach(async () => {
  cleanup();
  await settleIpc();
  clearMocks();
});

const saves = () =>
  calls.filter((c) => c.cmd === 'settings_set').map((c) => c.args.settings as Settings);
const notifySwitch = () =>
  screen.getByRole('switch', { name: 'Notify about new approvals' }) as HTMLButtonElement;
const note = () => screen.getByRole('note');

/** A port whose read answers `state` and whose request answers `outcome` (recorded). */
function fakePort(state: NoticePermissionState, outcome?: NoticePermissionRequestOutcome) {
  const read = mock(() => Promise.resolve(state));
  const request = mock(() => Promise.resolve(outcome ?? { asked: true, state: 'authorized' }));
  return {
    port: {
      read,
      request,
      takeIntroduction: mock(() => Promise.resolve(true)),
    } as NoticePermissionPort,
    read,
    request,
  };
}

/** A port whose request the test answers by hand (duplicate clicks, the asking note, outcomes). */
function heldRequestPort(state: NoticePermissionState) {
  const read = mock(() => Promise.resolve(state));
  let resolve!: (outcome: NoticePermissionRequestOutcome) => void;
  const pending = new Promise<NoticePermissionRequestOutcome>((res) => {
    resolve = res;
  });
  const request = mock(() => pending);
  return {
    port: {
      read,
      request,
      takeIntroduction: mock(() => Promise.resolve(true)),
    } as NoticePermissionPort,
    read,
    request,
    resolve,
  };
}

/** A port whose read the test answers by hand (a read still out shows the neutral note). */
function heldReadPort() {
  let resolve!: (state: NoticePermissionState) => void;
  const pending = new Promise<NoticePermissionState>((res) => {
    resolve = res;
  });
  const read = mock(() => pending);
  const request = mock(() => Promise.resolve({ asked: true, state: 'authorized' }));
  return {
    port: {
      read,
      request,
      takeIntroduction: mock(() => Promise.resolve(true)),
    } as NoticePermissionPort,
    read,
    request,
    resolve,
  };
}

/** A port whose read rejects. */
function refusingPort() {
  const read = mock(() => Promise.reject(new Error('the record could not be read')));
  const request = mock(() => Promise.resolve({ asked: true, state: 'authorized' }));
  return {
    port: {
      read,
      request,
      takeIntroduction: mock(() => Promise.resolve(true)),
    } as NoticePermissionPort,
    read,
    request,
  };
}

async function open(
  client: QueryClient = createQueryClient(),
  port: NoticePermissionPort | null = null,
) {
  render(
    <QueryClientProvider client={client}>
      <NoticePermissionPortContext.Provider value={port}>
        <PlatformContext value={info}>
          <ToastProvider>
            <SettingsDialog onClose={mock()} onSecurity={mock()} />
          </ToastProvider>
        </PlatformContext>
      </NoticePermissionPortContext.Provider>
    </QueryClientProvider>,
  );
  await screen.findByRole('radiogroup', { name: 'Theme' });
  return { user: userEvent.setup() };
}

describe('SettingsDialog with a bound notice-permission port', () => {
  test('the read refreshes on every open: a later external authorization shows next time', async () => {
    let answer: NoticePermissionState = 'denied';
    const read = mock(() => Promise.resolve(answer));
    const port = {
      read,
      request: mock(() => Promise.resolve({ asked: true, state: 'authorized' })),
      takeIntroduction: mock(() => Promise.resolve(true)),
    } as NoticePermissionPort;
    const client = createQueryClient();
    await open(client, port);
    await screen.findByText(noticePermissionNote('denied') ?? '');
    expect(read).toHaveBeenCalledTimes(1);
    cleanup();
    answer = 'authorized';
    await open(client, port);
    await screen.findByText(noticePermissionNote('authorized') ?? '');
    expect(read).toHaveBeenCalledTimes(2);
    expect(read.mock.calls.length).toBe(2);
  });

  test('quiet and unknown stand as their own honest words and never ask', async () => {
    for (const state of ['quiet', 'unknown'] as const) {
      const { port, read, request } = fakePort(state);
      await open(createQueryClient(), port);
      expect(note().textContent).toBe(
        settingsPermissionNote('macos', { state, failed: false, asking: false }) ?? '',
      );
      expect(note().textContent).not.toContain('allows AppRafter to show');
      await act(() => settleIpc());
      expect(read).toHaveBeenCalledTimes(1);
      expect(request).not.toHaveBeenCalled();
      cleanup();
    }
  });

  test('a failed read claims nothing and asks for nothing', async () => {
    const { port, read, request } = refusingPort();
    await open(createQueryClient(), port);
    await screen.findByText('Notification permission could not be checked.');
    expect(note().textContent).not.toContain('allows AppRafter to show');
    await act(() => settleIpc());
    expect(read).toHaveBeenCalledTimes(1);
    expect(request).not.toHaveBeenCalled();
  });

  test('while the read is out the note stays neutral, and the answer lands as it is', async () => {
    const held = heldReadPort();
    await open(createQueryClient(), held.port);
    expect(note().textContent).toBe('Notification permission has not been checked.');
    await act(async () => held.resolve('quiet'));
    await screen.findByText(noticePermissionNote('quiet') ?? '');
  });

  test('an unsupported read says the app cannot deliver here, granted none', async () => {
    const { port, request } = fakePort('unsupported');
    await open(createQueryClient(), port);
    expect(note().textContent).toBe(noticePermissionNote('unsupported'));
    await act(() => settleIpc());
    expect(request).not.toHaveBeenCalled();
  });

  test('off→on asks once, after the save succeeded, with no second app confirmation', async () => {
    const held = heldRequestPort('not_determined');
    const { user } = await open(createQueryClient(), held.port);
    expect(note().textContent).toBe(
      'AppRafter has not asked macOS for notification permission yet.',
    );
    await user.click(notifySwitch());
    await until('the save to go out', () => saves().at(-1)?.osNotify === true);
    // The switch itself is the gesture: no second dialog, no Continue, before macOS's own prompt.
    expect(screen.queryByRole('button', { name: 'Continue' })).toBeNull();
    expect(document.querySelectorAll('[role="dialog"]')).toHaveLength(1);
    await until('the opt-in request', () => held.request.mock.calls.length === 1);
    expect(held.read).toHaveBeenCalledTimes(1);
    expect(note().textContent).toBe('Asking macOS to allow AppRafter’s notifications…');
    await act(async () => held.resolve({ asked: true, state: 'authorized' }));
    await screen.findByText(noticePermissionNote('authorized') ?? '');
    expect(held.request).toHaveBeenCalledTimes(1);
  });

  test('a refused request leaves the honest not-asked words, and no grant', async () => {
    const held = heldRequestPort('not_determined');
    const { user } = await open(createQueryClient(), held.port);
    await user.click(notifySwitch());
    await until('the opt-in request', () => held.request.mock.calls.length === 1);
    await act(async () => held.resolve({ asked: false, state: 'not_determined' }));
    await screen.findByText('AppRafter has not asked macOS for notification permission yet.');
    expect(note().textContent).not.toContain('allows AppRafter to show');
  });

  test('a failed save asks for nothing', async () => {
    const { port, read, request } = fakePort('not_determined');
    refuseSaves = true;
    const { user } = await open(createQueryClient(), port);
    await user.click(notifySwitch());
    // The refused change leaves the view; the save never succeeded, so nothing was asked.
    await waitFor(() => expect(notifySwitch().getAttribute('aria-checked')).toBe('false'));
    await act(() => settleIpc());
    expect(read).toHaveBeenCalledTimes(1);
    expect(request).not.toHaveBeenCalled();
  });

  test('an already answered state asks for nothing: denied keeps its words under an off→on', async () => {
    const { port, read, request } = fakePort('denied');
    const { user } = await open(createQueryClient(), port);
    await screen.findByText(noticePermissionNote('denied') ?? '');
    await user.click(notifySwitch());
    await waitFor(() => expect(notifySwitch().getAttribute('aria-checked')).toBe('true'));
    await act(() => settleIpc());
    expect(read).toHaveBeenCalledTimes(1);
    expect(request).not.toHaveBeenCalled();
    expect(note().textContent).toBe(noticePermissionNote('denied') ?? '');
  });

  test('a duplicate off→on gesture asks nothing more once the permission is answered', async () => {
    const { port, read, request } = fakePort('not_determined');
    const { user } = await open(createQueryClient(), port);
    await user.click(notifySwitch());
    await screen.findByText(noticePermissionNote('authorized') ?? '');
    expect(request).toHaveBeenCalledTimes(1);
    // Off again, on again: the second explicit gesture re-arms, the known authorized answer holds.
    await user.click(notifySwitch());
    await waitFor(() => expect(notifySwitch().getAttribute('aria-checked')).toBe('false'));
    await user.click(notifySwitch());
    await waitFor(() => expect(notifySwitch().getAttribute('aria-checked')).toBe('true'));
    await act(() => settleIpc());
    expect(request).toHaveBeenCalledTimes(1);
    expect(read).toHaveBeenCalledTimes(1);
  });

  test('with no port the note is exactly the pre-WI-995 words: Windows’s own, others neutral', async () => {
    info = appInfo({ os: 'linux' });
    await open(createQueryClient(), null);
    expect(note().textContent).toBe(staticPermissionNote('linux') ?? NOTICE_PERMISSION_UNCHECKED);
    cleanup();
    info = appInfo({ os: 'windows' });
    await open(createQueryClient(), null);
    expect(note().textContent).toBe(staticPermissionNote('windows') ?? '');
    await act(() => settleIpc());
    expect(saves()).toEqual([]);
    expect(calls.filter((c) => /permission/i.test(c.cmd))).toEqual([]);
  });

  test('a bound dialog never invents a permission command: the port is the only door', async () => {
    const { port } = fakePort('not_determined');
    const { user } = await open(createQueryClient(), port);
    await user.click(notifySwitch());
    await screen.findByText(noticePermissionNote('authorized') ?? '');
    expect(calls.filter((c) => /permission|notice/i.test(c.cmd))).toEqual([]);
  });
});
