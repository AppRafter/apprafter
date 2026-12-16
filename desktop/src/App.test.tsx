// SPDX-License-Identifier: FSL-1.1-Apache-2.0
import { afterEach, beforeEach, describe, expect, test } from 'bun:test';
import { emit } from '@tauri-apps/api/event';
import { clearMocks, mockIPC, mockWindows } from '@tauri-apps/api/mocks';
import { act, cleanup, getConfig, render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { App } from './App';
import { DESKTOP_ERROR_CODES } from './ipc/generated/errors';
import { LOCK_CHANGED, QUITTING } from './ipc/generated/events';
import type { LockState } from './ipc/generated/LockState';
import type { Quitting } from './ipc/generated/Quitting';
import type { Settings } from './ipc/generated/Settings';
import { resetOperations } from './ipc/operations';
import {
  noticePermissionAskExplanation,
  noticePermissionNote,
  windowsPermissionNote,
} from './state/noticePermissionCopy';
import { appInfo, authInfo, lockState, settings } from './test/fixtures';
import { settleIpc, until } from './test/settle';

let calls: { cmd: string; args: unknown }[];
let appInfoAnswer: () => unknown;
let lockAnswer: () => unknown;
let settingsAnswer: () => unknown;
/** WI-993's foreground permission commands, as the UI meets them: only macOS is ever answered. */
let noticePermissionAnswer: () => unknown;
let noticePermissionRequestAnswer: () => unknown;
/** WI-997's once-per-installation marker, as the UI meets it: one offer per test's "install". */
let noticeIntroductionOffered: boolean;
/** When set, the take fails the way a failed marker write does. */
let noticeIntroductionFailure: boolean;
let holdRequest: boolean;
let releaseRequest: ((outcome: { asked: boolean; state: 'authorized' | 'denied' }) => void) | null;
/** The page theme when the page said it was ready. */
let themeAtReveal: string | undefined;
/** Settled once the page asks window_ready. */
let windowShown: Promise<void>;
let windowShows: () => void;

beforeEach(() => {
  calls = [];
  appInfoAnswer = () => appInfo();
  lockAnswer = () => lockState({ locked: false });
  settingsAnswer = () => settings();
  noticePermissionAnswer = () => 'unsupported';
  noticePermissionRequestAnswer = () => ({ asked: false, state: 'unsupported' });
  noticeIntroductionOffered = false;
  noticeIntroductionFailure = false;
  holdRequest = false;
  releaseRequest = null;
  themeAtReveal = undefined;
  windowShown = new Promise((resolve) => {
    windowShows = resolve;
  });
  mockWindows('main');
  mockIPC(
    (cmd, args) => {
      calls.push({ cmd, args });
      if (cmd === 'app_info') return appInfoAnswer();
      if (cmd === 'lock_status') return lockAnswer();
      if (cmd === 'settings_get') return settingsAnswer();
      if (cmd === 'settings_set') return (args as { settings: Settings }).settings;
      if (cmd === 'notice_permission_read') return noticePermissionAnswer();
      if (cmd === 'notice_permission_request') {
        if (holdRequest) {
          return new Promise((resolve) => {
            releaseRequest = resolve;
          });
        }
        return noticePermissionRequestAnswer();
      }
      if (cmd === 'notice_permission_introduction_take') {
        // The native take's decision, as the UI meets it on an eligible
        // macOS: the first take claims the once-per-installation offer
        // (showIntroduction true), every later one answers false. A write
        // that fails is the error it is.
        if (noticeIntroductionFailure) {
          return refusal('the marker could not be written');
        }
        if (noticeIntroductionOffered) return { showIntroduction: false };
        noticeIntroductionOffered = true;
        return { showIntroduction: true };
      }
      if (cmd === 'op_list') return [];
      if (cmd === 'target_list')
        return { targets: [], unreadable: [], cliDefault: { status: 'unset' } };
      if (cmd === 'tray_info') return { capability: { status: 'unknown' }, closeNotice: null };
      if (cmd === 'window_ready') {
        themeAtReveal = document.documentElement.dataset.theme;
        windowShows();
      }
      return null;
    },
    { shouldMockEvents: true },
  );
});

afterEach(async () => {
  cleanup();
  await settleIpc();
  resetOperations();
  clearMocks();
  delete document.documentElement.dataset.theme;
});

const paint = () => act(() => new Promise((resolve) => setTimeout(resolve, 50)));
/**
 * Long enough for anything the page would do on its own: answers, effects, their timers. Only
 * before what must NOT have happened: a slow machine can only make such a check miss, never
 * fail it. What must have happened is waited for as an event (`shown`).
 */
const idle = async () => {
  for (let turn = 0; turn < 4; turn += 1) await paint();
};
/**
 * The page asked window_ready, then a turn passed in which nothing more was asked: the event
 * itself, never a time (GOTCHA-332). Awaited as findBy* awaits, so React runs meanwhile.
 */
const shown = async () => {
  await getConfig().asyncWrapper(() => windowShown);
  await act(() => settleIpc());
};
const count = (cmd: string) => calls.filter((c) => c.cmd === cmd).length;

function held<T>(): { promise: Promise<T>; resolve: (value: T) => void } {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((res) => (resolve = res));
  return { promise, resolve };
}

const refusal = (message: string) =>
  Promise.reject({
    code: DESKTOP_ERROR_CODES.INTERNAL,
    message,
    help: null,
    causes: [],
    fields: {},
  });

test('unlocked, the app opens on the Targets view and shows its window once', async () => {
  render(<App />);
  expect(await screen.findByRole('heading', { name: 'Open a cluster' })).toBeDefined();
  await shown();
  expect(count('app_info')).toBe(1);
  expect(count('window_ready')).toBe(1);
});

test('locked at start, the app is the lock screen, in the chosen theme', async () => {
  lockAnswer = () => lockState({ reason: 'startup' });
  settingsAnswer = () => settings({ theme: 'light' });
  render(<App />);
  expect(await screen.findByRole('heading', { name: 'AppRafter is locked' })).toBeDefined();
  expect(screen.queryByRole('heading', { name: 'Open a cluster' })).toBeNull();
  await shown();
  expect(document.documentElement.dataset.theme).toBe('light');
  expect(calls.find((c) => c.cmd === 'theme_apply')?.args).toEqual({ theme: 'light' });
  expect(calls.filter((c) => c.cmd === 'plugin:window|set_theme')).toEqual([]);
});

test('the window shows without an animation frame: WebKitGTK runs none while it is hidden', async () => {
  const frame = globalThis.requestAnimationFrame;
  globalThis.requestAnimationFrame = () => 0;
  try {
    render(<App />);
    expect(await screen.findByRole('heading', { name: 'Open a cluster' })).toBeDefined();
    await shown();
    expect(count('window_ready')).toBe(1);
  } finally {
    globalThis.requestAnimationFrame = frame;
  }
});

test('the window shows only once there is a first screen to show', async () => {
  const lock = held<LockState>();
  lockAnswer = () => lock.promise;
  render(<App />);
  await idle();
  expect(count('lock_status')).toBe(1);
  expect(count('window_ready')).toBe(0);
  await act(async () => lock.resolve(lockState({ locked: false })));
  expect(await screen.findByRole('heading', { name: 'Open a cluster' })).toBeDefined();
  await shown();
  expect(count('window_ready')).toBe(1);
});

test('the window shows only once the theme is applied: no dark page before a light one', async () => {
  const stored = held<Settings>();
  settingsAnswer = () => stored.promise;
  lockAnswer = () => lockState({ reason: 'startup' });
  render(<App />);
  expect(await screen.findByRole('heading', { name: 'AppRafter is locked' })).toBeDefined();
  await idle();
  expect(count('window_ready')).toBe(0);
  await act(async () => stored.resolve(settings({ theme: 'light' })));
  await shown();
  expect(count('window_ready')).toBe(1);
  expect(themeAtReveal).toBe('light');
});

test('settings that cannot be read leave the default theme, and the window shows', async () => {
  settingsAnswer = () => refusal('settings.json is unreadable');
  render(<App />);
  expect(await screen.findByRole('heading', { name: 'Open a cluster' })).toBeDefined();
  await shown();
  expect(count('window_ready')).toBe(1);
});

test('a quit waiting for operations shows that it is stopping them, not a dead page', async () => {
  render(<App />);
  expect(await screen.findByRole('heading', { name: 'Open a cluster' })).toBeDefined();
  await act(async () => {
    await emit(QUITTING, { running: 2, waitMs: 15_000 } satisfies Quitting);
  });
  expect(await screen.findByRole('heading', { name: 'Stopping 2 operations…' })).toBeDefined();
  expect(
    screen.getByText('AppRafter quits once they have stopped, within 15 seconds.'),
  ).toBeDefined();
  expect(screen.queryByRole('heading', { name: 'Open a cluster' })).toBeNull();
  expect(document.querySelector('header.titlebar')).not.toBeNull();
});

test('over the lock screen too, and in the singular for one', async () => {
  lockAnswer = () => lockState({ reason: 'startup' });
  render(<App />);
  expect(await screen.findByRole('heading', { name: 'AppRafter is locked' })).toBeDefined();
  await act(async () => {
    await emit(QUITTING, { running: 1, waitMs: 15_000 } satisfies Quitting);
  });
  expect(await screen.findByRole('heading', { name: 'Stopping 1 operation…' })).toBeDefined();
  expect(screen.getByText('AppRafter quits once it has stopped, within 15 seconds.')).toBeDefined();
  expect(screen.queryByRole('heading', { name: 'AppRafter is locked' })).toBeNull();
});

test('when app_info fails, the error shows under a title bar, and the window shows', async () => {
  appInfoAnswer = () => refusal('the shell has not started yet');
  settingsAnswer = () => settings({ theme: 'light' });
  render(<App />);
  expect((await screen.findByRole('alert')).textContent).toContain('the shell has not started yet');
  // Without decorations (Windows) the bar is what moves the window and closes it.
  expect(document.querySelector('header.titlebar')).not.toBeNull();
  await shown();
  expect(count('window_ready')).toBe(1);
  // The theme applies above the platform gate, so the error has it too.
  expect(themeAtReveal).toBe('light');
});

const unavailable = (reason: string) =>
  Promise.reject({
    code: DESKTOP_ERROR_CODES.AUTH_UNAVAILABLE,
    message: `device-owner authentication is unavailable here (${reason})`,
    help: null,
    causes: [],
    fields: { reason },
  });

test('Linux without a polkit agent: the field comes after the refusal, and no lock keeps it', async () => {
  // As Rust: polkit is the way until it finds no agent; the PAM route and its field from then
  // on; and every lock forgets that again.
  let agentMissing = false;
  let state = lockState({ reason: 'startup', seq: 0 });
  appInfoAnswer = () =>
    appInfo({ auth: authInfo({ method: 'polkit', passwordField: agentMissing }) });
  lockAnswer = () => state;
  mockIPC(
    (cmd, args) => {
      calls.push({ cmd, args });
      if (cmd === 'unlock') {
        agentMissing = true;
        return unavailable('no_agent');
      }
      if (cmd === 'unlock_with_password') {
        if (!agentMissing) return unavailable('use_system_prompt');
        state = lockState({ locked: false, seq: state.seq + 1 });
        return state;
      }
      if (cmd === 'app_info') return appInfoAnswer();
      if (cmd === 'lock_status') return lockAnswer();
      if (cmd === 'settings_get') return settingsAnswer();
      if (cmd === 'op_list') return [];
      if (cmd === 'target_list')
        return { targets: [], unreadable: [], cliDefault: { status: 'unset' } };
      if (cmd === 'tray_info') return { capability: { status: 'unknown' }, closeNotice: null };
      return null;
    },
    { shouldMockEvents: true },
  );
  render(<App />);
  const user = userEvent.setup();
  await screen.findByRole('heading', { name: 'AppRafter is locked' });
  expect(screen.queryByLabelText('System password')).toBeNull();

  await user.click(screen.getByRole('button', { name: 'Unlock' }));
  await user.type(await screen.findByLabelText('System password'), 'hunter2{Enter}');
  expect(await screen.findByRole('heading', { name: 'Open a cluster' })).toBeDefined();
  expect(calls.find((c) => c.cmd === 'unlock_with_password')?.args).toEqual({
    password: 'hunter2',
  });

  // An idle lock: Rust forgot the missing agent, so the field would answer use_system_prompt.
  agentMissing = false;
  state = lockState({ reason: 'idle', seq: state.seq + 1 });
  await act(async () => {
    await emit(LOCK_CHANGED, state);
  });
  expect(await screen.findByRole('heading', { name: 'AppRafter is locked' })).toBeDefined();
  expect(screen.queryByLabelText('System password')).toBeNull();
  await idle();
  expect(screen.queryByLabelText('System password')).toBeNull();
  // What must have happened, waited for as such (GOTCHA-332), and nothing more after it.
  await until('the lock read app_info again', () => count('app_info') === 4);
  await act(() => settleIpc());
  expect(screen.getByRole('button', { name: 'Unlock' }).textContent).toBe('Unlock');
  // The start, the refusal, the unlock (D.4a F17: the first views after it read it again) and
  // the lock.
  expect(count('app_info')).toBe(4);
});

// The notification-permission ask (WI-995) over the real typed client: these mounted tests mock
// only actual Tauri IPC — notice_permission_read / notice_permission_request, exactly as WI-993
// registered them — never a port. The gate binds the client at its known.os boundary, macOS
// only. Held to: the session's first real lock→unlock reads once and explains, offering Continue
// / Not now (only Continue asks macOS, once, after the read); the app starting unlocked, an
// already denied or unreadable read, the notify setting off, Not now and every later lock/unlock
// stay silent; a lock mid-request takes the ask away and its answer reopens nothing; the saved
// off→on asks after the save succeeded, in that order; and off macOS no notice_permission
// command ever leaves the page. No test touches the OS.
describe('the notice-permission ask (WI-995)', () => {
  let seq = 0;
  beforeEach(() => {
    seq = 0;
  });
  /** One lock transition, as Rust announces it: the event is the wait, never a clock. */
  const changeLock = (locked: boolean) =>
    act(async () => {
      seq += 1;
      await emit(LOCK_CHANGED, lockState({ locked, seq, reason: locked ? 'idle' : null }));
    });

  const reads = () => calls.filter((c) => c.cmd === 'notice_permission_read').length;
  const asks = () => calls.filter((c) => c.cmd === 'notice_permission_request').length;
  const takes = () => calls.filter((c) => c.cmd === 'notice_permission_introduction_take').length;
  const position = (cmd: string) =>
    calls.findIndex((c) => c.cmd === cmd) === -1
      ? Number.POSITIVE_INFINITY
      : calls.findIndex((c) => c.cmd === cmd);

  test('the first unlock reads once and explains; only Continue asks macOS', async () => {
    appInfoAnswer = () => appInfo({ os: 'macos' });
    noticePermissionAnswer = () => 'not_determined';
    lockAnswer = () => lockState({ reason: 'startup' });
    render(<App />);
    await screen.findByRole('heading', { name: 'AppRafter is locked' });
    expect(reads()).toBe(0);
    expect(asks()).toBe(0);
    await changeLock(false);
    expect(await screen.findByText(noticePermissionAskExplanation())).toBeDefined();
    expect(screen.getByRole('button', { name: 'Continue' })).toBeDefined();
    expect(screen.getByRole('button', { name: 'Not now' })).toBeDefined();
    // The real read, by its real name, after the unlock — and no ask until the owner continues.
    expect(reads()).toBe(1);
    expect(asks()).toBe(0);
    const user = userEvent.setup();
    await user.click(screen.getByRole('button', { name: 'Continue' }));
    await until('the request', () => asks() === 1);
    await act(() => settleIpc());
    await until(
      'the ask closed',
      () => screen.queryByRole('button', { name: 'Continue' }) === null,
    );
    expect(asks()).toBe(1);
    expect(reads()).toBe(1);
    expect(position('notice_permission_read')).toBeLessThan(position('notice_permission_request'));
  });

  test('Continue asks once, however often it is clicked; the answer closes the ask', async () => {
    appInfoAnswer = () => appInfo({ os: 'macos' });
    noticePermissionAnswer = () => 'not_determined';
    holdRequest = true;
    lockAnswer = () => lockState({ reason: 'startup' });
    render(<App />);
    await screen.findByRole('heading', { name: 'AppRafter is locked' });
    await changeLock(false);
    await screen.findByText(noticePermissionAskExplanation());
    const user = userEvent.setup();
    await user.click(screen.getByRole('button', { name: 'Continue' }));
    await until('the request', () => asks() === 1);
    await user.click(screen.getByRole('button', { name: 'Continue' }));
    await user.click(screen.getByRole('button', { name: 'Continue' }));
    expect(asks()).toBe(1);
    await act(async () => releaseRequest?.({ asked: true, state: 'authorized' }));
    await until(
      'the ask closed',
      () => screen.queryByRole('button', { name: 'Continue' }) === null,
    );
    expect(reads()).toBe(1);
  });

  test('Not now closes without asking, and no later lock/unlock asks again', async () => {
    appInfoAnswer = () => appInfo({ os: 'macos' });
    noticePermissionAnswer = () => 'not_determined';
    lockAnswer = () => lockState({ reason: 'startup' });
    render(<App />);
    await screen.findByRole('heading', { name: 'AppRafter is locked' });
    await changeLock(false);
    await screen.findByText(noticePermissionAskExplanation());
    const user = userEvent.setup();
    await user.click(screen.getByRole('button', { name: 'Not now' }));
    await until('the ask closed', () => screen.queryByRole('button', { name: 'Not now' }) === null);
    expect(asks()).toBe(0);
    await changeLock(true);
    await changeLock(false);
    await act(() => settleIpc());
    expect(reads()).toBe(1);
    expect(screen.queryByRole('button', { name: 'Continue' })).toBeNull();
    expect(screen.queryByRole('button', { name: 'Not now' })).toBeNull();
  });

  test('Not now keeps the introduction one-time across a restart; the explicit opt-in still asks', async () => {
    const user = userEvent.setup();
    appInfoAnswer = () => appInfo({ os: 'macos' });
    noticePermissionAnswer = () => 'not_determined';
    lockAnswer = () => lockState({ reason: 'startup' });

    // Session 1: the first unlock explains once; Not now asks macOS for
    // nothing and saves no preference — only the marker took the offer.
    render(<App />);
    await screen.findByRole('heading', { name: 'AppRafter is locked' });
    await changeLock(false);
    expect(await screen.findByText(noticePermissionAskExplanation())).toBeDefined();
    expect(takes()).toBe(1);
    expect(position('notice_permission_read')).toBeLessThan(
      position('notice_permission_introduction_take'),
    );
    await user.click(screen.getByRole('button', { name: 'Not now' }));
    await until('the ask closed', () => screen.queryByRole('button', { name: 'Not now' }) === null);
    expect(asks()).toBe(0);
    expect(calls.some((c) => c.cmd === 'settings_set')).toBe(false);

    // The restart: fresh session and settings objects (a fresh App holds a
    // fresh query client), the same installation. The panel must not come
    // back while macOS still records not_determined.
    cleanup();
    await act(() => settleIpc());
    render(<App />);
    await screen.findByRole('heading', { name: 'AppRafter is locked' });
    await changeLock(false);
    await screen.findByRole('heading', { name: 'Open a cluster' });
    await act(() => settleIpc());
    expect(reads()).toBe(2);
    expect(takes()).toBe(2);
    expect(asks()).toBe(0);
    expect(screen.queryByRole('button', { name: 'Continue' })).toBeNull();
    expect(screen.queryByRole('button', { name: 'Not now' })).toBeNull();

    // The Settings opt-in is independent of the marker: a later off→on
    // still asks, after its own save succeeded.
    settingsAnswer = () => settings({ osNotify: false });
    await user.click(screen.getByRole('button', { name: 'Settings ⌘,' }));
    await screen.findByRole('dialog', { name: 'Settings' });
    await user.click(screen.getByRole('switch', { name: 'Notify about new approvals' }));
    await until('the off save', () => calls.some((c) => c.cmd === 'settings_set'));
    await act(() => settleIpc());
    noticePermissionRequestAnswer = () => ({ asked: true, state: 'authorized' });
    await user.click(screen.getByRole('switch', { name: 'Notify about new approvals' }));
    await until('the opt-in request', () => asks() === 1);
    expect(position('settings_set')).toBeLessThan(position('notice_permission_request'));
    expect(await screen.findByText('macOS allows AppRafter to show notifications.')).toBeDefined();

    // A later restart with macOS reporting denied: no automatic ask and
    // no take — the read's honest answer is where the restart stops.
    cleanup();
    await act(() => settleIpc());
    settingsAnswer = () => settings();
    noticePermissionAnswer = () => 'denied';
    render(<App />);
    await screen.findByRole('heading', { name: 'AppRafter is locked' });
    await changeLock(false);
    await screen.findByRole('heading', { name: 'Open a cluster' });
    await act(() => settleIpc());
    expect(reads()).toBe(4);
    expect(takes()).toBe(2);
    expect(asks()).toBe(1);
    expect(screen.queryByRole('button', { name: 'Continue' })).toBeNull();
    expect(screen.queryByRole('button', { name: 'Not now' })).toBeNull();
  });

  test('an already denied read shows nothing at the first unlock', async () => {
    appInfoAnswer = () => appInfo({ os: 'macos' });
    noticePermissionAnswer = () => 'denied';
    lockAnswer = () => lockState({ reason: 'startup' });
    render(<App />);
    await screen.findByRole('heading', { name: 'AppRafter is locked' });
    await changeLock(false);
    await until('the read', () => reads() === 1);
    await act(() => settleIpc());
    expect(asks()).toBe(0);
    expect(screen.queryByRole('button', { name: 'Continue' })).toBeNull();
    expect(screen.queryByRole('button', { name: 'Not now' })).toBeNull();
  });

  test('a read that fails shows nothing and asks for nothing', async () => {
    appInfoAnswer = () => appInfo({ os: 'macos' });
    noticePermissionAnswer = () =>
      Promise.reject({
        code: DESKTOP_ERROR_CODES.INTERNAL,
        message: 'the record could not be read',
        help: null,
        causes: [],
        fields: {},
      });
    lockAnswer = () => lockState({ reason: 'startup' });
    render(<App />);
    await screen.findByRole('heading', { name: 'AppRafter is locked' });
    await changeLock(false);
    await until('the read', () => reads() === 1);
    await act(() => settleIpc());
    expect(asks()).toBe(0);
    expect(screen.queryByRole('button', { name: 'Continue' })).toBeNull();
  });

  test('a take that fails proves nothing, so this mount introduces nothing and never asks', async () => {
    appInfoAnswer = () => appInfo({ os: 'macos' });
    noticePermissionAnswer = () => 'not_determined';
    noticeIntroductionFailure = true;
    lockAnswer = () => lockState({ reason: 'startup' });
    render(<App />);
    await screen.findByRole('heading', { name: 'AppRafter is locked' });
    await changeLock(false);
    await until('the take', () => takes() === 1);
    await act(() => settleIpc());
    // Fail closed on eligibility: no confirmed offer, no introduction.
    expect(screen.queryByRole('button', { name: 'Continue' })).toBeNull();
    expect(screen.queryByRole('button', { name: 'Not now' })).toBeNull();
    expect(asks()).toBe(0);
  });

  test('the app starting unlocked never reads or asks', async () => {
    appInfoAnswer = () => appInfo({ os: 'macos' });
    noticePermissionAnswer = () => 'not_determined';
    render(<App />);
    await screen.findByRole('heading', { name: 'Open a cluster' });
    await idle();
    expect(reads()).toBe(0);
    expect(asks()).toBe(0);
    expect(screen.queryByRole('button', { name: 'Continue' })).toBeNull();
  });

  test('with the notify setting off, the first unlock stays silent', async () => {
    appInfoAnswer = () => appInfo({ os: 'macos' });
    noticePermissionAnswer = () => 'not_determined';
    settingsAnswer = () => settings({ osNotify: false });
    lockAnswer = () => lockState({ reason: 'startup' });
    render(<App />);
    await screen.findByRole('heading', { name: 'AppRafter is locked' });
    await changeLock(false);
    await screen.findByRole('heading', { name: 'Open a cluster' });
    await act(() => settleIpc());
    expect(reads()).toBe(0);
    expect(screen.queryByRole('button', { name: 'Continue' })).toBeNull();
  });

  test('a cold unlock whose saved switch is still unread waits for it, then asks', async () => {
    appInfoAnswer = () => appInfo({ os: 'macos' });
    noticePermissionAnswer = () => 'not_determined';
    const storedSettings = held<Settings>();
    settingsAnswer = () => storedSettings.promise;
    lockAnswer = () => lockState({ reason: 'startup' });
    render(<App />);
    await screen.findByRole('heading', { name: 'AppRafter is locked' });
    await changeLock(false);
    await idle();
    expect(reads()).toBe(0);
    await act(async () => storedSettings.resolve(settings({ osNotify: true })));
    expect(await screen.findByText(noticePermissionAskExplanation())).toBeDefined();
    expect(reads()).toBe(1);
  });

  test('a lock mid-request takes the ask away; the answer reopens nothing and the next unlock stays silent', async () => {
    appInfoAnswer = () => appInfo({ os: 'macos' });
    noticePermissionAnswer = () => 'not_determined';
    holdRequest = true;
    lockAnswer = () => lockState({ reason: 'startup' });
    render(<App />);
    await screen.findByRole('heading', { name: 'AppRafter is locked' });
    await changeLock(false);
    await screen.findByText(noticePermissionAskExplanation());
    const user = userEvent.setup();
    await user.click(screen.getByRole('button', { name: 'Continue' }));
    await until('the request', () => asks() === 1);
    await changeLock(true);
    await until(
      'the ask gone at the lock',
      () => screen.queryByRole('button', { name: 'Continue' }) === null,
    );
    await act(async () => releaseRequest?.({ asked: true, state: 'denied' }));
    await act(() => settleIpc());
    expect(screen.queryByRole('button', { name: 'Close' })).toBeNull();
    expect(screen.queryByText(noticePermissionNote('denied'))).toBeNull();
    await changeLock(false);
    await act(() => settleIpc());
    expect(reads()).toBe(1);
    expect(asks()).toBe(1);
    expect(screen.queryByRole('button', { name: 'Continue' })).toBeNull();
    expect(screen.queryByRole('button', { name: 'Not now' })).toBeNull();
  });

  test('the saved off→on asks after the save succeeded', async () => {
    appInfoAnswer = () => appInfo({ os: 'macos' });
    noticePermissionAnswer = () => 'not_determined';
    noticePermissionRequestAnswer = () => ({ asked: true, state: 'authorized' });
    settingsAnswer = () => settings({ osNotify: false });
    render(<App />);
    await screen.findByRole('heading', { name: 'Open a cluster' });
    const user = userEvent.setup();
    await user.click(screen.getByRole('button', { name: 'Settings ⌘,' }));
    await screen.findByRole('dialog', { name: 'Settings' });
    // Opening Settings refreshed the status once (WI-995): the read, by its real name.
    await until('the open read', () => reads() === 1);
    await user.click(screen.getByRole('switch', { name: 'Notify about new approvals' }));
    await until('the opt-in request', () => asks() === 1);
    // The one ask followed this save, not preceded it; the known not_determined answer needed
    // no second read.
    expect(position('settings_set')).toBeLessThan(position('notice_permission_request'));
    expect(reads()).toBe(1);
    expect(asks()).toBe(1);
    expect(await screen.findByText('macOS allows AppRafter to show notifications.')).toBeDefined();
    expect(screen.queryByRole('button', { name: 'Continue' })).toBeNull();
  });

  test('off macOS no notice_permission command ever leaves the page', async () => {
    settingsAnswer = () => settings({ osNotify: false });
    noticePermissionAnswer = () => 'unsupported';
    lockAnswer = () => lockState({ reason: 'startup' });
    render(<App />);
    await screen.findByRole('heading', { name: 'AppRafter is locked' });
    await changeLock(false);
    await screen.findByRole('heading', { name: 'Open a cluster' });
    const user = userEvent.setup();
    await user.click(screen.getByRole('button', { name: 'Settings Ctrl+,' }));
    await screen.findByRole('dialog', { name: 'Settings' });
    await user.click(screen.getByRole('switch', { name: 'Notify about new approvals' }));
    await until('the save', () => calls.some((c) => c.cmd === 'settings_set'));
    await act(() => settleIpc());
    expect(calls.filter((c) => c.cmd.startsWith('notice_permission'))).toEqual([]);
    expect(screen.getByRole('note').textContent).toBe(
      'Notification permission has not been checked.',
    );
  });
});

// The Windows Settings read (WI-998) over the real typed client: these mounted tests mock only
// actual Tauri IPC — notice_permission_read by its real name, exactly as WI-993 registered it —
// and the gate binds the read-only Windows port at its known.os boundary. Held to: nothing
// reads, asks or introduces at startup, at an unlock, or behind the notify switch; opening
// Windows Settings reads once by the real command's name and shows the honest status, and a
// status changed outside shows on the next open; a failed read claims nothing. No test touches
// the OS.
describe('the Windows Settings read (WI-998)', () => {
  let seq = 0;
  beforeEach(() => {
    seq = 0;
  });
  /** One lock transition, as Rust announces it: the event is the wait, never a clock. */
  const changeLock = (locked: boolean) =>
    act(async () => {
      seq += 1;
      await emit(LOCK_CHANGED, lockState({ locked, seq, reason: locked ? 'idle' : null }));
    });

  const reads = () => calls.filter((c) => c.cmd === 'notice_permission_read').length;
  const asks = () => calls.filter((c) => c.cmd === 'notice_permission_request').length;
  const takes = () => calls.filter((c) => c.cmd === 'notice_permission_introduction_take').length;

  test('opening Windows Settings reads the real command once; reopening refreshes the answer', async () => {
    appInfoAnswer = () => appInfo({ os: 'windows' });
    noticePermissionAnswer = () => 'denied';
    render(<App />);
    await screen.findByRole('heading', { name: 'Open a cluster' });
    await idle();
    // Nothing at startup: the read belongs to the Settings open alone.
    expect(reads()).toBe(0);
    const user = userEvent.setup();
    await user.click(screen.getByRole('button', { name: 'Settings Ctrl+,' }));
    await screen.findByRole('dialog', { name: 'Settings' });
    await until('the open read', () => reads() === 1);
    expect(screen.getByRole('note').textContent).toBe(windowsPermissionNote('denied'));
    // Esc closes; the next open re-mounts the dialog and re-reads: deny→enable shows with no
    // restart.
    await user.keyboard('{Escape}');
    await until(
      'the dialog gone',
      () => screen.queryByRole('dialog', { name: 'Settings' }) === null,
    );
    noticePermissionAnswer = () => 'authorized';
    await user.click(screen.getByRole('button', { name: 'Settings Ctrl+,' }));
    await screen.findByRole('dialog', { name: 'Settings' });
    await until('the reopened read', () => reads() === 2);
    expect(screen.getByRole('note').textContent).toBe(windowsPermissionNote('authorized'));
    expect(asks()).toBe(0);
    expect(takes()).toBe(0);
  });

  test('an unlock on Windows never reads, asks or introduces', async () => {
    appInfoAnswer = () => appInfo({ os: 'windows' });
    noticePermissionAnswer = () => 'unsupported';
    lockAnswer = () => lockState({ reason: 'startup' });
    render(<App />);
    await screen.findByRole('heading', { name: 'AppRafter is locked' });
    await changeLock(false);
    await screen.findByRole('heading', { name: 'Open a cluster' });
    await idle();
    expect(reads()).toBe(0);
    expect(asks()).toBe(0);
    expect(takes()).toBe(0);
    expect(screen.queryByRole('button', { name: 'Continue' })).toBeNull();
    expect(screen.queryByRole('button', { name: 'Not now' })).toBeNull();
  });

  test('the notify switch saves with no permission command and no grant claim', async () => {
    appInfoAnswer = () => appInfo({ os: 'windows' });
    noticePermissionAnswer = () => 'denied';
    settingsAnswer = () => settings({ osNotify: false });
    render(<App />);
    await screen.findByRole('heading', { name: 'Open a cluster' });
    const user = userEvent.setup();
    await user.click(screen.getByRole('button', { name: 'Settings Ctrl+,' }));
    await screen.findByRole('dialog', { name: 'Settings' });
    await until('the open read', () => reads() === 1);
    await user.click(screen.getByRole('switch', { name: 'Notify about new approvals' }));
    await until('the save', () => calls.some((c) => c.cmd === 'settings_set'));
    await act(() => settleIpc());
    expect(calls.filter((c) => c.cmd === 'notice_permission_request')).toEqual([]);
    expect(calls.filter((c) => c.cmd === 'notice_permission_introduction_take')).toEqual([]);
    expect(reads()).toBe(1);
    expect(screen.getByRole('note').textContent).toBe(windowsPermissionNote('denied'));
  });

  test('a read that fails claims nothing', async () => {
    appInfoAnswer = () => appInfo({ os: 'windows' });
    noticePermissionAnswer = () =>
      Promise.reject({
        code: DESKTOP_ERROR_CODES.INTERNAL,
        message: 'the setting could not be read',
        help: null,
        causes: [],
        fields: {},
      });
    render(<App />);
    await screen.findByRole('heading', { name: 'Open a cluster' });
    const user = userEvent.setup();
    await user.click(screen.getByRole('button', { name: 'Settings Ctrl+,' }));
    await screen.findByRole('dialog', { name: 'Settings' });
    await until('the read attempt', () => reads() === 1);
    await screen.findByText('Notification permission could not be checked.');
    expect(asks()).toBe(0);
    expect(takes()).toBe(0);
  });
});
