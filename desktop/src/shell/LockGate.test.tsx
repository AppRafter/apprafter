// SPDX-License-Identifier: FSL-1.1-Apache-2.0
import { afterEach, beforeEach, describe, expect, mock, test } from 'bun:test';
import {
  defaultScheduler,
  notifyManager,
  type QueryClient,
  QueryClientProvider,
} from '@tanstack/react-query';
import { emit } from '@tauri-apps/api/event';
import { clearMocks, mockIPC, mockWindows } from '@tauri-apps/api/mocks';
import { act, cleanup, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { type ReactNode, useEffect } from 'react';
import { ModalFrame } from '../components/Modal';
import { ToastProvider } from '../components/Toast';
import type { AppInfo } from '../ipc/generated/AppInfo';
import { LOCK_CHANGED, STORE_CHANGED } from '../ipc/generated/events';
import type { LockState } from '../ipc/generated/LockState';
import type { TargetListReport } from '../ipc/generated/TargetListReport';
import type { TrayInfo } from '../ipc/generated/TrayInfo';
import { attach, operationsSnapshot, resetOperations } from '../ipc/operations';
import { ACTIVITY_INTERVAL_MS } from '../state/lock';
import { STORE_FIELD_PLACEHOLDER } from '../state/lockText';
import { APP_INFO_KEY, PlatformContext, usePlatform } from '../state/platform';
import { createQueryClient } from '../state/queryClient';
import { TRAY_KEY } from '../state/tray';
import { appInfo, authInfo, lockState, settings, targetSummary } from '../test/fixtures';
import { settleIpc } from '../test/settle';
import { LockGate } from './LockGate';
import { PlatformGate } from './PlatformGate';
import { Shell } from './Shell';
import { TrayCloseNotice } from './TrayCloseNotice';

let calls: string[];
let status: LockState;
let unlockAnswer: () => unknown;
let mounts: number;

beforeEach(() => {
  calls = [];
  status = lockState();
  unlockAnswer = () => lockState({ locked: false });
  mounts = 0;
  mockWindows('main');
  mockIPC(
    (cmd) => {
      calls.push(cmd);
      if (cmd === 'lock_status') return status;
      if (cmd === 'unlock') return unlockAnswer();
      if (cmd === 'op_subscribe') return { subscription: calls.length, replay: [] };
      if (cmd === 'plugin:window|is_maximized') return false;
      return null;
    },
    { shouldMockEvents: true },
  );
});

afterEach(async () => {
  cleanup();
  notifyManager.setScheduler(defaultScheduler);
  await settleIpc();
  resetOperations();
  clearMocks();
});

const settle = () => new Promise((resolve) => setTimeout(resolve, 0));

function ShellProbe() {
  useEffect(() => {
    mounts += 1;
  }, []);
  return <div>the shell</div>;
}

function gate({
  client = createQueryClient(),
  now,
}: {
  client?: QueryClient;
  now?: () => number;
} = {}) {
  render(
    <QueryClientProvider client={client}>
      <PlatformContext value={appInfo()}>
        <LockGate {...(now !== undefined && { now })}>
          <ShellProbe />
        </LockGate>
      </PlatformContext>
    </QueryClientProvider>,
  );
  return userEvent.setup();
}

const changed = (state: LockState) =>
  act(async () => {
    await emit(LOCK_CHANGED, state);
    await settle();
  });

describe('LockGate', () => {
  test('locked, only the lock screen renders: the shell is not mounted at all', async () => {
    gate();
    expect(await screen.findByRole('heading', { name: 'AppRafter is locked' })).toBeDefined();
    expect(screen.queryByText('the shell')).toBeNull();
    expect(mounts).toBe(0);
  });

  test('unlocked, the shell renders and the lock screen does not', async () => {
    status = lockState({ locked: false });
    gate();
    expect(await screen.findByText('the shell')).toBeDefined();
    expect(screen.queryByRole('heading', { name: 'AppRafter is locked' })).toBeNull();
  });

  test('a lock unmounts the shell and drops cached data, keeping what the lock screen reads', async () => {
    status = lockState({ locked: false });
    const client = createQueryClient();
    client.setQueryData(['target', 'prod-eu'], { nodes: 3 });
    client.setQueryData(['app-info'], appInfo());
    // The tray owner's safe entry (WI-952): kept with the lock screen's own, capability and
    // request id only — while the shell's unlocked data still goes.
    client.setQueryData<TrayInfo>(TRAY_KEY, {
      capability: { status: 'available' },
      closeNotice: null,
    });
    gate({ client });
    await screen.findByText('the shell');
    await changed(lockState({ reason: 'manual' }));
    expect(screen.getByRole('heading', { name: 'AppRafter is locked' })).toBeDefined();
    expect(screen.queryByText('the shell')).toBeNull();
    expect(client.getQueryData(['target', 'prod-eu'])).toBeUndefined();
    expect(client.getQueryData(['app-info'])).toBeDefined();
    expect(client.getQueryData<TrayInfo>(TRAY_KEY)).toEqual({
      capability: { status: 'available' },
      closeNotice: null,
    });
  });

  test('every lock puts what app_info said in question; the state the app starts in does not', async () => {
    const client = createQueryClient();
    client.setQueryData(APP_INFO_KEY, appInfo());
    const inQuestion = () => client.getQueryState(APP_INFO_KEY)?.isInvalidated;
    const user = gate({ client });
    await screen.findByRole('heading', { name: 'AppRafter is locked' });
    // Locked at start: app_info was read just before, by the gate above this one.
    expect(inQuestion()).toBe(false);
    await user.click(screen.getByRole('button', { name: 'Unlock' }));
    await screen.findByText('the shell');
    expect(inQuestion()).toBe(false);
    // Rust forgets a missing polkit agent on every lock: the field it showed may be gone.
    await changed(lockState({ reason: 'idle', seq: 2 }));
    expect(inQuestion()).toBe(true);
  });

  test('an unlock mounts the shell once when its answer comes before the event', async () => {
    const user = gate();
    await user.click(await screen.findByRole('button', { name: 'Unlock' }));
    await act(settle);
    expect(screen.getByText('the shell')).toBeDefined();
    await changed(lockState({ locked: false }));
    expect(mounts).toBe(1);
  });

  test('…and once when the event comes before the answer', async () => {
    let answer!: (state: LockState) => void;
    unlockAnswer = () => new Promise((resolve) => (answer = resolve));
    const user = gate();
    await user.click(await screen.findByRole('button', { name: 'Unlock' }));
    await changed(lockState({ locked: false }));
    expect(screen.getByText('the shell')).toBeDefined();
    await act(async () => {
      answer(lockState({ locked: false }));
      await settle();
    });
    expect(mounts).toBe(1);
  });

  test(`activity is reported at most once per ${ACTIVITY_INTERVAL_MS / 1000} s, and only while unlocked`, async () => {
    status = lockState({ locked: false });
    let clock = 1_000_000;
    const user = gate({ now: () => clock });
    await screen.findByText('the shell');
    await user.keyboard('a');
    await user.click(screen.getByText('the shell'));
    expect(calls.filter((c) => c === 'activity')).toHaveLength(1);
    clock += ACTIVITY_INTERVAL_MS - 1;
    await user.keyboard('b');
    expect(calls.filter((c) => c === 'activity')).toHaveLength(1);
    clock += 1;
    await user.keyboard('c');
    expect(calls.filter((c) => c === 'activity')).toHaveLength(2);
    await changed(lockState({ reason: 'manual' }));
    clock += ACTIVITY_INTERVAL_MS;
    await user.keyboard('d');
    expect(calls.filter((c) => c === 'activity')).toHaveLength(2);
  });

  test('scrolling is activity too, heard by a passive listener that never holds a scroll up', async () => {
    status = lockState({ locked: false });
    const added: { type: string; options: unknown }[] = [];
    const original = window.addEventListener;
    window.addEventListener = function (
      this: Window,
      type: string,
      listener: EventListenerOrEventListenerObject,
      options?: boolean | AddEventListenerOptions,
    ) {
      added.push({ type, options });
      original.call(this, type, listener, options);
    } as typeof window.addEventListener;
    try {
      gate();
      await screen.findByText('the shell');
    } finally {
      window.addEventListener = original;
    }
    expect(added.find((a) => a.type === 'wheel')?.options).toEqual({
      capture: true,
      passive: true,
    });
    await act(async () => {
      window.dispatchEvent(new WheelEvent('wheel', { deltaY: 40 }));
      await settle();
    });
    expect(calls.filter((c) => c === 'activity')).toHaveLength(1);
  });

  test('after an unlock, what the shell follows as it mounts is subscribed to once', async () => {
    function Follows() {
      useEffect(() => attach(7), []);
      return <div>the shell</div>;
    }
    render(
      <QueryClientProvider client={createQueryClient()}>
        <PlatformContext value={appInfo()}>
          <LockGate>
            <Follows />
          </LockGate>
        </PlatformContext>
      </QueryClientProvider>,
    );
    await screen.findByRole('heading', { name: 'AppRafter is locked' });
    await changed(lockState({ locked: false, sinceMs: 1, seq: 1 }));
    await screen.findByText('the shell');
    await act(settle);
    expect(calls.filter((c) => c === 'op_subscribe')).toHaveLength(1);
    expect(calls).not.toContain('op_unsubscribe');
  });

  test('a lock forgets what the operations store showed; the unlock follows it again', async () => {
    status = lockState({ locked: false });
    gate();
    await screen.findByText('the shell');
    attach(7);
    await act(settle);
    expect(operationsSnapshot().get(7)?.live).toBe(true);
    await changed(lockState({ reason: 'manual' }));
    expect(operationsSnapshot().get(7)?.live).toBe(false);
    await changed(lockState({ locked: false }));
    await act(settle);
    expect(calls.filter((c) => c === 'op_subscribe')).toHaveLength(2);
    expect(operationsSnapshot().get(7)?.live).toBe(true);
  });
});

describe('LockGate under the PlatformGate: the field a lock puts in question', () => {
  /** Linux without a polkit agent: the PAM route, and the lock screen's own field. */
  const PAM = appInfo({ auth: authInfo({ method: 'pam', passwordField: true }) });

  test('the commit that shows the lock has no field; the re-read that lands brings it back', async () => {
    let reads = 0;
    let reread!: (info: typeof PAM) => void;
    mockIPC(
      (cmd) => {
        calls.push(cmd);
        if (cmd === 'app_info') {
          reads += 1;
          if (reads === 1) return PAM;
          return new Promise((resolve) => (reread = resolve));
        }
        if (cmd === 'lock_status') return lockState({ locked: false });
        if (cmd === 'plugin:window|is_maximized') return false;
        return null;
      },
      { shouldMockEvents: true },
    );
    render(
      <QueryClientProvider client={createQueryClient()}>
        <PlatformGate>
          <LockGate>
            <ShellProbe />
          </LockGate>
        </PlatformGate>
      </QueryClientProvider>,
    );
    await screen.findByText('the shell');
    // TanStack hands every observer its news on a later task (setTimeout 0): hold them all, so
    // what is on screen is exactly what the commit that shows the lock rendered.
    const held: (() => void)[] = [];
    notifyManager.setScheduler((notify) => {
      held.push(notify);
    });
    const runHeld = () =>
      act(async () => {
        for (const notify of held.splice(0)) notify();
      });
    await act(async () => {
      await emit(LOCK_CHANGED, lockState({ reason: 'idle', seq: 2 }));
    });
    // The lock's own news: the commit that mounts the lock screen.
    await runHeld();
    expect(screen.getByRole('heading', { name: 'AppRafter is locked' })).toBeDefined();
    expect(reads).toBe(2);
    expect(screen.queryByLabelText('System password')).toBeNull();
    expect(screen.getByRole('button', { name: 'Unlock' }).textContent).toBe('Unlock');
    // The re-read's news that it started: still nothing that may be stale.
    await runHeld();
    expect(screen.queryByLabelText('System password')).toBeNull();
    // It lands, and says the field is still the way.
    await act(async () => {
      reread(PAM);
      await settle();
    });
    await runHeld();
    expect(screen.getByLabelText('System password')).toBeDefined();
  });
  test('a lock the app starts in shows the field at once: app_info has just answered', async () => {
    mockIPC(
      (cmd) => {
        calls.push(cmd);
        if (cmd === 'app_info') return PAM;
        if (cmd === 'lock_status') return lockState({ reason: 'startup' });
        if (cmd === 'plugin:window|is_maximized') return false;
        return null;
      },
      { shouldMockEvents: true },
    );
    render(
      <QueryClientProvider client={createQueryClient()}>
        <PlatformGate>
          <LockGate>
            <ShellProbe />
          </LockGate>
        </PlatformGate>
      </QueryClientProvider>,
    );
    expect(await screen.findByLabelText('System password')).toBeDefined();
    expect(calls.filter((c) => c === 'app_info')).toHaveLength(1);
  });
});

// D.4a F17: the Shell, which reads app_info again on the window's focus and on Rust's word that
// the store changed, is unmounted while locked; the lock screen lived on what app_info said
// before the lock (P-6, P-7) and kept asking for a lock password a terminal's `lock off` had
// removed (D-5). The first views after the unlock kept it too.
describe('LockGate: the lock screen follows the target store', () => {
  const PAM = appInfo({ auth: authInfo({ method: 'pam', passwordField: true }) });
  const PROTECTED = appInfo({
    secrets: {
      mode: 'locked',
      slots: ['password', 'recovery_key'],
      protected: true,
      store: '~/.config/apprafter',
      problem: null,
      helloHere: false,
      onlyRecoveryHere: false,
      rotationRunning: false,
    },
  });

  /**
   * app_info answers from `answers` in turn, then the last one again (an answer can be held);
   * `changeTo(info)` makes `info` every later answer: the store changed.
   */
  function platform(answers: (AppInfo | Promise<AppInfo>)[], lock: LockState = lockState()) {
    const queue = [...answers];
    let reads = 0;
    mockIPC(
      (cmd) => {
        calls.push(cmd);
        if (cmd === 'app_info') {
          reads += 1;
          return queue.length > 1 ? queue.shift() : queue[0];
        }
        if (cmd === 'lock_status') return lock;
        if (cmd === 'op_subscribe') return { subscription: calls.length, replay: [] };
        if (cmd === 'plugin:window|is_maximized') return false;
        return null;
      },
      { shouldMockEvents: true },
    );
    return {
      reads: () => reads,
      changeTo: (info: AppInfo) => {
        queue.splice(0, queue.length, info);
      },
    };
  }

  function Probe() {
    const info = usePlatform();
    return <div>{`the shell; secrets ${info.secrets.protected ? 'protected' : 'in files'}`}</div>;
  }

  function gated() {
    render(
      <QueryClientProvider client={createQueryClient()}>
        <PlatformGate>
          <LockGate>
            <Probe />
          </LockGate>
        </PlatformGate>
      </QueryClientProvider>,
    );
  }

  test('locked, the window gaining the focus reads app_info again; the field being typed into stays', async () => {
    let answer!: (info: AppInfo) => void;
    const app = platform([PAM, new Promise<AppInfo>((resolve) => (answer = resolve))]);
    gated();
    expect(await screen.findByLabelText('System password')).toBeDefined();
    expect(app.reads()).toBe(1);
    await act(async () => {
      await emit('tauri://focus', null);
      await settle();
    });
    expect(app.reads()).toBe(2);
    // Nothing put the field in question: it stays while app_info is read.
    expect(screen.getByLabelText('System password')).toBeDefined();
    await act(async () => {
      answer(PAM);
      await settle();
    });
    expect(screen.getByLabelText('System password')).toBeDefined();
  });

  test("locked, Rust's word that the store changed reads app_info again, the field withheld until it answers", async () => {
    let answer!: (info: AppInfo) => void;
    const app = platform([PAM, new Promise<AppInfo>((resolve) => (answer = resolve))]);
    gated();
    expect(await screen.findByLabelText('System password')).toBeDefined();
    await act(async () => {
      await emit(STORE_CHANGED, null);
      await settle();
    });
    expect(app.reads()).toBe(2);
    expect(screen.queryByLabelText('System password')).toBeNull();
    await act(async () => {
      answer(PAM);
      await settle();
    });
    expect(screen.getByLabelText('System password')).toBeDefined();
  });

  test("D-5: a terminal's lock off under the locked app; the lock screen offers the system's Unlock with no focus", async () => {
    platform([PROTECTED, appInfo()]);
    gated();
    expect(await screen.findByPlaceholderText(STORE_FIELD_PLACEHOLDER)).toBeDefined();
    await act(async () => {
      await emit(STORE_CHANGED, null);
      await settle();
    });
    // The store's field goes (its own submit button is called Unlock too); the OS's Unlock stays.
    await waitFor(() =>
      expect(screen.queryByPlaceholderText(STORE_FIELD_PLACEHOLDER) === null).toBe(true),
    );
    expect(screen.getByRole('button', { name: 'Unlock' })).toBeDefined();
  });

  test('an unlock reads app_info again before it follows the operations again; the page shows the answer with no focus', async () => {
    const app = platform([PROTECTED], lockState({ locked: false }));
    expect(app.reads()).toBe(0);
    gated();
    expect(await screen.findByText('the shell; secrets protected')).toBeDefined();
    attach(7);
    await changed(lockState({ reason: 'manual', seq: 1 }));
    // The store changes while locked, unheard (a folder below the root: P-6).
    app.changeTo(appInfo());
    const before = calls.length;
    await changed(lockState({ locked: false, seq: 2 }));
    const after = calls.slice(before);
    expect(after.indexOf('app_info')).toBeGreaterThanOrEqual(0);
    expect(after.indexOf('app_info')).toBeLessThan(after.indexOf('op_subscribe'));
    expect(await screen.findByText('the shell; secrets in files')).toBeDefined();
  });
});

// WI-793: the bell and the Inbox view live inside the gate, not beside it — pending and locked
// hold neither, the lock unmounts both with the shell, and an unlock starts the session fresh
// on the Targets view (no Inbox view or count restored). The real Shell under the real
// LockGate, over the existing IPC mock seam only.
describe('LockGate around the real Shell: the bell and the Inbox view live and die with the unlock', () => {
  const TARGETS: TargetListReport = {
    targets: [targetSummary()],
    unreadable: [],
    cliDefault: { status: 'set', name: 'prod-eu' },
  };

  function gatedShell() {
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
    return userEvent.setup();
  }

  test('locked: neither bell nor page; the unlock mounts both; the next lock removes both; the unlock after starts fresh on the Targets view', async () => {
    clearMocks();
    mockWindows('main');
    let unlocks = 0;
    mockIPC(
      (cmd) => {
        calls.push(cmd);
        if (cmd === 'lock_status') return status;
        // Rust numbers transitions: each unlock's answer follows the seq it overtakes.
        if (cmd === 'unlock') {
          unlocks += 1;
          return lockState({ locked: false, seq: unlocks });
        }
        if (cmd === 'op_list') return [];
        if (cmd === 'target_list') return TARGETS;
        if (cmd === 'settings_get') return settings();
        if (cmd === 'app_info') return appInfo();
        if (cmd === 'op_subscribe') return { subscription: calls.length, replay: [] };
        if (cmd === 'plugin:window|is_maximized') return false;
        return null;
      },
      { shouldMockEvents: true },
    );
    const user = gatedShell();
    await screen.findByRole('heading', { name: 'AppRafter is locked' });
    expect(
      screen.queryByRole('button', { name: 'Notifications, unread count unavailable' }),
    ).toBeNull();
    expect(screen.queryByRole('heading', { level: 1, name: 'Notifications' })).toBeNull();
    await user.click(screen.getByRole('button', { name: 'Unlock' }));
    const bell = await screen.findByRole('button', {
      name: 'Notifications, unread count unavailable',
    });
    await user.click(bell);
    expect(screen.getByRole('heading', { level: 1, name: 'Notifications' })).toBeDefined();
    await changed(lockState({ reason: 'manual', seq: 2 }));
    expect(screen.getByRole('heading', { name: 'AppRafter is locked' })).toBeDefined();
    expect(
      screen.queryByRole('button', { name: 'Notifications, unread count unavailable' }),
    ).toBeNull();
    expect(screen.queryByRole('heading', { level: 1, name: 'Notifications' })).toBeNull();
    await user.click(screen.getByRole('button', { name: 'Unlock' }));
    expect(await screen.findByRole('heading', { name: 'Open a cluster' })).toBeDefined();
    expect(screen.queryByRole('heading', { level: 1, name: 'Notifications' })).toBeNull();
  });

  function setupRealShellMocks() {
    clearMocks();
    mockWindows('main');
    let unlocks = 0;
    mockIPC(
      (cmd) => {
        calls.push(cmd);
        if (cmd === 'lock_status') return status;
        if (cmd === 'unlock') {
          unlocks += 1;
          return lockState({ locked: false, seq: unlocks });
        }
        if (cmd === 'op_list') return [];
        if (cmd === 'target_list') return TARGETS;
        if (cmd === 'settings_get') return settings();
        if (cmd === 'app_info') return appInfo();
        if (cmd === 'op_subscribe') return { subscription: calls.length, replay: [] };
        if (cmd === 'plugin:window|is_maximized') return false;
        return null;
      },
      { shouldMockEvents: true },
    );
    return gatedShell();
  }

  test('idle lock unmounts Shell while locked and restores open cluster tabs on unlock', async () => {
    const user = setupRealShellMocks();
    await screen.findByRole('heading', { name: 'AppRafter is locked' });
    await user.click(screen.getByRole('button', { name: 'Unlock' }));
    await user.click(await screen.findByRole('button', { name: 'Open prod-eu' }));
    await user.click(screen.getByRole('button', { name: 'Applications' }));
    expect(screen.getByRole('tab', { name: /prod-eu/ }).getAttribute('aria-selected')).toBe('true');

    await changed(lockState({ reason: 'idle', seq: 2 }));
    expect(screen.getByRole('heading', { name: 'AppRafter is locked' })).toBeDefined();
    expect(screen.queryByRole('tab', { name: /prod-eu/ })).toBeNull();

    await user.click(screen.getByRole('button', { name: 'Unlock' }));
    const restoredTab = await screen.findByRole('tab', { name: /prod-eu/ });
    expect(restoredTab.getAttribute('aria-selected')).toBe('true');
    expect(await screen.findByRole('heading', { level: 1, name: 'Applications' })).toBeDefined();
  });

  test('idle lock preserves open tabs in the strip while still resetting Inbox view to Targets', async () => {
    const user = setupRealShellMocks();
    await screen.findByRole('heading', { name: 'AppRafter is locked' });
    await user.click(screen.getByRole('button', { name: 'Unlock' }));
    await user.click(await screen.findByRole('button', { name: 'Open prod-eu' }));
    await user.click(
      await screen.findByRole('button', { name: 'Notifications, unread count unavailable' }),
    );
    expect(screen.getByRole('heading', { level: 1, name: 'Notifications' })).toBeDefined();

    await changed(lockState({ reason: 'idle', seq: 2 }));
    expect(screen.queryByRole('tab', { name: /prod-eu/ })).toBeNull();

    await user.click(screen.getByRole('button', { name: 'Unlock' }));
    expect(await screen.findByRole('heading', { name: 'Open a cluster' })).toBeDefined();
    expect(screen.queryByRole('heading', { level: 1, name: 'Notifications' })).toBeNull();
    expect(screen.getByRole('tab', { name: /prod-eu/ })).toBeDefined();
  });

  test('secrets_locked clears saved cluster tabs on unlock', async () => {
    const user = setupRealShellMocks();
    await screen.findByRole('heading', { name: 'AppRafter is locked' });
    await user.click(screen.getByRole('button', { name: 'Unlock' }));
    await user.click(await screen.findByRole('button', { name: 'Open prod-eu' }));
    expect(screen.getByRole('tab', { name: /prod-eu/ })).toBeDefined();

    await changed(lockState({ reason: 'secrets_locked', seq: 2 }));
    expect(screen.getByRole('heading', { name: 'AppRafter is locked' })).toBeDefined();

    await user.click(screen.getByRole('button', { name: 'Unlock' }));
    expect(await screen.findByRole('heading', { name: 'Open a cluster' })).toBeDefined();
    expect(screen.queryByRole('tab', { name: /prod-eu/ })).toBeNull();
  });

  test('manual lock clears saved cluster tabs on unlock', async () => {
    const user = setupRealShellMocks();
    await screen.findByRole('heading', { name: 'AppRafter is locked' });
    await user.click(screen.getByRole('button', { name: 'Unlock' }));
    await user.click(await screen.findByRole('button', { name: 'Open prod-eu' }));
    expect(screen.getByRole('tab', { name: /prod-eu/ })).toBeDefined();

    await changed(lockState({ reason: 'manual', seq: 2 }));
    expect(screen.getByRole('heading', { name: 'AppRafter is locked' })).toBeDefined();

    await user.click(screen.getByRole('button', { name: 'Unlock' }));
    expect(await screen.findByRole('heading', { name: 'Open a cluster' })).toBeDefined();
    expect(screen.queryByRole('tab', { name: /prod-eu/ })).toBeNull();
  });
});

// WI-911: the tray close notice (WI-907) answers the native close, and answering it must not
// count as activity — a close that reset the idle timer would lock the app the moment its user
// had said to keep running in the tray. WI-898 will render the notice outside the gate, so the
// tests do too: the gate's capture listeners hear the whole window, and leave exactly the
// notice's own modal layer out — its panel and its backdrop sit outside the inner marker.
describe('LockGate beside the tray close notice: answering the notice is not activity', () => {
  const pings = () => calls.filter((c) => c === 'activity').length;
  const button = (name: string) => screen.getByRole('button', { name });

  /**
   * The gate unlocked, with `beside` mounted next to it as its own render — the notice, or an
   * unrelated dialog. Two renders give them separate containers, siblings under the body:
   * neither inerts the other, and the gate's window listeners still hear both.
   */
  async function unlockedWith(beside: ReactNode, clock: () => number) {
    status = lockState({ locked: false });
    render(
      <QueryClientProvider client={createQueryClient()}>
        <PlatformContext value={appInfo()}>
          <LockGate now={clock}>
            <ShellProbe />
          </LockGate>
        </PlatformContext>
      </QueryClientProvider>,
    );
    await screen.findByText('the shell');
    const view = render(beside);
    return { user: userEvent.setup(), view };
  }

  /** The pure notice over mocked choice callbacks that change nothing on their own. */
  function noticeNode() {
    const onContinue = mock(() => {});
    const onCancel = mock(() => {});
    const node = (
      <TrayCloseNotice
        settings={settings()}
        mode="files"
        locked={false}
        onContinue={onContinue}
        onCancel={onCancel}
      />
    );
    return { onContinue, onCancel, node };
  }

  test('its button, Esc on the panel, its backdrop, and a wheel over it ping nothing and spend no idle time', async () => {
    const clock = 1_000_000;
    const { onContinue, onCancel, node } = noticeNode();
    const { user } = await unlockedWith(node, () => clock);
    const panel = screen.getByRole('dialog');

    await user.click(button('Keep running'));
    expect(pings()).toBe(0);
    // The focus parked on the panel itself: Esc lands on the layer's dialog, outside the
    // inner marker.
    panel.focus();
    await user.keyboard('{Escape}');
    expect(pings()).toBe(0);
    await user.click(document.querySelector('.modal-layer') as HTMLElement);
    expect(pings()).toBe(0);
    await act(async () => {
      panel.dispatchEvent(new WheelEvent('wheel', { deltaY: 40, bubbles: true }));
      await settle();
    });
    expect(pings()).toBe(0);
    // The choices still went out — continue once, cancel twice.
    expect(onContinue).toHaveBeenCalledTimes(1);
    expect(onCancel).toHaveBeenCalledTimes(2);
    // None of it was activity, so none of it moved the throttle: the first use outside the
    // notice pings at once, though the clock has not moved a millisecond.
    await user.click(screen.getByText('the shell'));
    expect(pings()).toBe(1);
  });

  test('an unrelated dialog is ordinary activity: its panel and its backdrop both ping', async () => {
    let clock = 1_000_000;
    const { user } = await unlockedWith(
      <ModalFrame labelledBy="unrelated-title" width={320} onClose={() => {}} dismissOnBackdrop>
        <div>an unrelated dialog</div>
      </ModalFrame>,
      () => clock,
    );
    await user.click(screen.getByRole('dialog'));
    expect(pings()).toBe(1);
    clock += ACTIVITY_INTERVAL_MS;
    await user.click(document.querySelector('.modal-layer') as HTMLElement);
    expect(pings()).toBe(2);
  });

  test('once the notice is gone, interacting beside it counts again', async () => {
    const clock = 1_000_000;
    const { onContinue, onCancel, node } = noticeNode();
    const { user, view } = await unlockedWith(node, () => clock);
    await user.click(button('Keep running'));
    expect(pings()).toBe(0);
    expect(onContinue).toHaveBeenCalledTimes(1);
    expect(onCancel).not.toHaveBeenCalled();
    view.unmount();
    expect(screen.queryByRole('dialog')).toBeNull();
    await user.click(screen.getByText('the shell'));
    expect(pings()).toBe(1);
  });
});
