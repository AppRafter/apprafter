// SPDX-License-Identifier: FSL-1.1-Apache-2.0
import { afterEach, beforeEach, describe, expect, mock, test } from 'bun:test';
import { type QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks';
import { act, cleanup, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { ToastProvider, ToastViewport } from '../components/Toast';
import type { AppInfo } from '../ipc/generated/AppInfo';
import { DESKTOP_ERROR_CODES } from '../ipc/generated/errors';
import type { Settings } from '../ipc/generated/Settings';
import type { TrayInfo } from '../ipc/generated/TrayInfo';
import { PlatformContext } from '../state/platform';
import { createQueryClient } from '../state/queryClient';
import { TRAY_KEY } from '../state/tray';
import { appInfo, authInfo, STORE_NOT_PRIVATE, STORE_PROBLEMS, settings } from '../test/fixtures';
import { toolchainReport, whoamiReport } from '../test/flows';
import { settleIpc, until } from '../test/settle';
import { PlatformGate } from './PlatformGate';
import { SettingsDialog } from './SettingsDialog';

interface HeldSave {
  readonly request: Settings;
  readonly resolve: (inUse: Settings) => void;
  readonly reject: (error: unknown) => void;
}

let calls: { cmd: string; args: Record<string, unknown> }[];
/** What app_info answers, for the tests that render the PlatformGate; `later` from the second. */
let info: AppInfo;
let later: AppInfo | null;
let stored: Settings;
let refuse: string | null;
/** Saves wait in `held` until answerHeld(); off, each is answered at once. */
let holding: boolean;
let held: HeldSave[];

const refusal = (message: string) => ({
  code: DESKTOP_ERROR_CODES.AUTH_UNAVAILABLE,
  message,
  help: null,
  causes: [],
  fields: {},
});

/** Rust's settings_set, as far as these tests need it: the lock cannot be switched on. */
function answer(save: HeldSave) {
  if (save.request.lockEnabled && !stored.lockEnabled) {
    save.reject(refusal('No system authentication.'));
    return;
  }
  stored = save.request;
  save.resolve(stored);
}

/**
 * Answers the held saves, the newest first, until `saves` are answered: what two saves in
 * flight at once would meet if the second reached Rust first. Each round waits for a save to be
 * held (an event), then for the IPC to go quiet, so saves asked together are answered
 * together; never for a time (GOTCHA-332). No save is left over.
 */
async function answerHeld(saves: number) {
  for (let answered = 0; answered < saves; ) {
    await until(`save ${answered + 1} of ${saves}`, () => held.length > 0);
    await act(() => settleIpc());
    const batch = held.splice(0).reverse();
    answered += batch.length;
    await act(async () => {
      for (const save of batch) answer(save);
    });
  }
  await act(() => settleIpc());
  expect(held).toEqual([]);
}

beforeEach(() => {
  calls = [];
  info = appInfo();
  later = null;
  stored = settings();
  refuse = null;
  holding = false;
  held = [];
  mockIPC((cmd, args) => {
    calls.push({ cmd, args: args as Record<string, unknown> });
    if (cmd === 'app_info') return reads() > 1 && later !== null ? later : info;
    if (cmd === 'settings_get') return stored;
    if (cmd === 'whoami') return whoamiReport({ status: 'skipped', reason: 'no_ping' });
    if (cmd === 'toolchain_status') return toolchainReport();
    if (cmd === 'settings_set' && holding) {
      const request = (args as { settings: Settings }).settings;
      return new Promise((resolve, reject) => held.push({ request, resolve, reject }));
    }
    if (cmd === 'settings_set') {
      if (refuse !== null) {
        return Promise.reject({
          code: refuse,
          message: 'No system authentication.',
          help: null,
          causes: [],
          fields: {},
        });
      }
      stored = (args as { settings: Settings }).settings;
      return stored;
    }
    return null;
  });
});

afterEach(async () => {
  cleanup();
  await settleIpc();
  clearMocks();
});

async function open(info: AppInfo = appInfo(), client: QueryClient = createQueryClient()) {
  const onClose = mock();
  const onSecurity = mock();
  render(
    <QueryClientProvider client={client}>
      <PlatformContext value={info}>
        <ToastProvider>
          <SettingsDialog onClose={onClose} onSecurity={onSecurity} />
          <ToastViewport />
        </ToastProvider>
      </PlatformContext>
    </QueryClientProvider>,
  );
  await screen.findByRole('radiogroup', { name: 'Theme' });
  return { user: userEvent.setup(), onClose, onSecurity, client };
}

/** Settings under the PlatformGate, as the app has it: app_info read by the gate. */
async function openInGate() {
  render(
    <QueryClientProvider client={createQueryClient()}>
      <PlatformGate>
        <ToastProvider>
          <SettingsDialog onClose={mock()} onSecurity={mock()} />
          <ToastViewport />
        </ToastProvider>
      </PlatformGate>
    </QueryClientProvider>,
  );
  await screen.findByRole('radiogroup', { name: 'Theme' });
  return userEvent.setup();
}

const reads = () => calls.filter((c) => c.cmd === 'app_info').length;

const SLEEP_ROW = 'Lock when the computer sleeps or locks';
const sleepSwitch = () => screen.getByRole('switch', { name: SLEEP_ROW }) as HTMLButtonElement;
const sleepRow = () => sleepSwitch().closest('.row') as HTMLElement;

const saved = () =>
  calls.filter((c) => c.cmd === 'settings_set').map((c) => c.args.settings as Settings);
const lastSaved = () => saved().at(-1);

describe('SettingsDialog', () => {
  test('each control saves the setting it shows', async () => {
    const { user } = await open(appInfo({ auth: authInfo({ biometricsChoice: true }) }));
    await user.click(screen.getByRole('radio', { name: 'Light' }));
    expect(lastSaved()?.theme).toBe('light');
    await user.click(screen.getByRole('switch', { name: 'Lock when the app starts' }));
    expect(lastSaved()?.lockOnStart).toBe(false);
    await user.click(screen.getByRole('switch', { name: SLEEP_ROW }));
    expect(lastSaved()?.lockOnSleep).toBe(false);
    await user.click(screen.getByRole('switch', { name: 'Prefer biometrics' }));
    expect(lastSaved()?.hello).toBe(false);
    await user.click(screen.getByRole('radio', { name: '30 min' }));
    expect(lastSaved()?.autoLock).toBe('30');
    await user.click(screen.getByRole('switch', { name: 'Require unlock' }));
    expect(lastSaved()?.lockEnabled).toBe(false);
    // Each save carries the others as they are now.
    expect(lastSaved()).toEqual(
      settings({
        theme: 'light',
        lockOnStart: false,
        lockOnSleep: false,
        hello: false,
        autoLock: '30',
        lockEnabled: false,
      }),
    );
  });

  test('with the lock off, what depends on it is disabled, not just dimmed', async () => {
    stored = settings({ lockEnabled: false });
    await open();
    expect(
      (screen.getByRole('switch', { name: 'Lock when the app starts' }) as HTMLButtonElement)
        .disabled,
    ).toBe(true);
    expect(sleepSwitch().disabled).toBe(true);
    for (const radio of within(
      screen.getByRole('radiogroup', { name: 'Auto-lock after inactivity' }),
    ).getAllByRole('radio')) {
      expect((radio as HTMLButtonElement).disabled).toBe(true);
    }
    expect((screen.getByRole('button', { name: 'Lock' }) as HTMLButtonElement).disabled).toBe(true);
    expect(
      (screen.getByRole('switch', { name: 'Require unlock' }) as HTMLButtonElement).disabled,
    ).toBe(false);
  });

  test('Live data and the approval notify row are mounted (D.5-h2, WI-985)', async () => {
    await open();
    expect(screen.queryByRole('switch', { name: 'Prefer biometrics' })).toBeNull();
    // Live data has something behind it now, so its two rows show.
    expect(screen.getByRole('radiogroup', { name: 'Refresh every' })).toBeDefined();
    expect(screen.getByRole('switch', { name: 'Pause when minimized' })).toBeDefined();
    // The approval switch is here now: the Linux notifier reads the saved osNotify (D.5-k2).
    expect(screen.getByRole('switch', { name: 'Notify about new approvals' })).toBeDefined();
    // The only note is the unchecked permission one: no state is claimed before WI-984 checks it.
    expect(screen.getByRole('note').textContent).toBe(
      'Notification permission has not been checked.',
    );
  });

  test('the notify row saves osNotify: unknown tray leaves it usable, the save carries only its change, and the value round-trips on reopening (WI-985)', async () => {
    const { user } = await open();
    const notify = () =>
      screen.getByRole('switch', { name: 'Notify about new approvals' }) as HTMLButtonElement;
    // The tray has not been checked in this bare dialog; OS notifications do not depend on it.
    expect(notify().disabled).toBe(false);
    expect(notify().getAttribute('aria-checked')).toBe('true');
    await user.click(notify());
    // Exactly one change: every unrelated setting rides as Rust held it.
    expect(lastSaved()).toEqual(settings({ osNotify: false }));
    await waitFor(() => expect(notify().getAttribute('aria-checked')).toBe('false'));
    // Reopening reads the value back from Rust's settings_get.
    cleanup();
    await open();
    expect(notify().getAttribute('aria-checked')).toBe('false');
    await user.click(notify());
    expect(lastSaved()).toEqual(settings());
    await waitFor(() => expect(notify().getAttribute('aria-checked')).toBe('true'));
  });

  test('one notify row beside the two tray rows; enabling asks for no permission and claims no delivery (WI-985)', async () => {
    const client = createQueryClient();
    client.setQueryData<TrayInfo>(TRAY_KEY, {
      capability: { status: 'unavailable', reason: 'This desktop shows no tray icons' },
      closeNotice: null,
    });
    stored = settings({ osNotify: false });
    const { user } = await open(appInfo(), client);
    // Exactly one row of each kind: the notify switch and TraySettings's two tray rows.
    expect(screen.getAllByRole('switch', { name: 'Notify about new approvals' })).toHaveLength(1);
    expect(screen.getAllByRole('switch', { name: 'Count in the tray icon' })).toHaveLength(1);
    expect(screen.getAllByRole('switch', { name: 'Close to tray' })).toHaveLength(1);
    // An unavailable tray dims the tray rows with their reason; the notify row stays usable.
    expect(
      (screen.getByRole('switch', { name: 'Count in the tray icon' }) as HTMLButtonElement)
        .disabled,
    ).toBe(true);
    expect(
      (screen.getByRole('switch', { name: 'Close to tray' }) as HTMLButtonElement).disabled,
    ).toBe(true);
    // The unchecked permission note, exactly: no state is claimed before WI-984 checks one.
    expect(screen.getByRole('note').textContent).toBe(
      'Notification permission has not been checked.',
    );
    const notify = screen.getByRole('switch', {
      name: 'Notify about new approvals',
    }) as HTMLButtonElement;
    await user.click(notify);
    expect(lastSaved()?.osNotify).toBe(true);
    await waitFor(() => expect(notify.getAttribute('aria-checked')).toBe('true'));
    // Enabling the setting is not a permission grant and promises no delivered notification.
    expect(screen.queryByText(/permission (granted|denied|ask)/i)).toBeNull();
    expect(screen.queryByText(/will (be )?(shown|delivered|sent)/i)).toBeNull();
    // And no permission command ever went out.
    expect(calls.filter((c) => /permission|notification/i.test(c.cmd))).toEqual([]);
  });

  test('the tray rows are mounted: saved preferences show and the unread read is honestly unknown (WI-901, WI-952)', async () => {
    const { client } = await open();
    const badge = screen.getByRole('switch', { name: 'Count in the tray icon' });
    const close = screen.getByRole('switch', { name: 'Close to tray' });
    // The saved booleans show whatever the capability says: nothing is forced false.
    expect(badge.getAttribute('aria-checked')).toBe('true');
    expect(close.getAttribute('aria-checked')).toBe('true');
    // No shared answer yet in this bare dialog: "not been checked", never a guess or a probe.
    expect((badge as HTMLButtonElement).disabled).toBe(true);
    expect((close as HTMLButtonElement).disabled).toBe(true);
    const unknown = 'Whether this desktop can show a tray icon has not been checked.';
    expect(screen.getAllByText(unknown)).toHaveLength(2);
    expect(screen.queryByText(/unsupported|unavailable/)).toBeNull();
    // A capability that has not answered saves nothing: there is no write on its own.
    expect(calls.filter((c) => c.cmd === 'settings_set')).toHaveLength(0);
    expect(client.getQueryData<TrayInfo>(TRAY_KEY)).toBeUndefined();
  });

  test('the tray rows follow the one shared read: available enables and saves; unknown dims, keeps the saved booleans and writes nothing (WI-952)', async () => {
    const client = createQueryClient();
    client.setQueryData<TrayInfo>(TRAY_KEY, {
      capability: { status: 'available' },
      closeNotice: null,
    });
    const { user } = await open(appInfo(), client);
    const badge = () => screen.getByRole('switch', { name: 'Count in the tray icon' });
    const close = () => screen.getByRole('switch', { name: 'Close to tray' });
    expect((badge() as HTMLButtonElement).disabled).toBe(false);
    await user.click(badge());
    await waitFor(() => expect(badge().getAttribute('aria-checked')).toBe('false'));
    expect(lastSaved()?.trayBadge).toBe(false);
    // The capability becomes unknown — as a lost native shell reads: the rows dim, the saved
    // booleans (this one just saved included) stay, and no write happens on the change.
    client.setQueryData<TrayInfo>(TRAY_KEY, {
      capability: { status: 'unknown', reason: 'The tray is not measurable right now.' },
      closeNotice: null,
    });
    await waitFor(() => expect((badge() as HTMLButtonElement).disabled).toBe(true));
    expect((close() as HTMLButtonElement).disabled).toBe(true);
    expect(badge().getAttribute('aria-checked')).toBe('false');
    expect(close().getAttribute('aria-checked')).toBe('true');
    expect(screen.getAllByText('The tray is not measurable right now.')).toHaveLength(2);
    expect(saved()).toHaveLength(1);
    // Offered again, the same shared entry serves the same rows — no second read of its own.
    client.setQueryData<TrayInfo>(TRAY_KEY, {
      capability: { status: 'available' },
      closeNotice: null,
    });
    await waitFor(() => expect((badge() as HTMLButtonElement).disabled).toBe(false));
    expect(saved()).toHaveLength(1);
  });

  test('locking with the computer: on while the computer tells both its locks and sleeps', async () => {
    await open();
    expect(sleepSwitch().disabled).toBe(false);
    expect(sleepSwitch().getAttribute('aria-checked')).toBe('true');
    expect(sleepRow().textContent).toContain(
      'When the screen locks or the computer goes to sleep.',
    );
    expect(sleepRow().dataset.disabled).toBeUndefined();
  });

  test('…on all the same when the computer tells neither, the note naming the limit', async () => {
    // Every source is still listened to — a `loginctl lock-session`, a screen saver started
    // later — so the owner must be able to switch locking with them off.
    const { user } = await open(appInfo({ sessionEvents: { lock: false, sleep: false } }));
    expect(sleepSwitch().disabled).toBe(false);
    expect(sleepRow().dataset.disabled).toBeUndefined();
    expect(sleepRow().textContent).toContain(
      'This computer does not tell AppRafter when it locks or sleeps.',
    );
    await user.click(sleepSwitch());
    expect(lastSaved()?.lockOnSleep).toBe(false);
  });

  test.each([
    [
      { lock: true, sleep: false },
      'AppRafter is told when the screen locks, not when the computer sleeps.',
    ],
    [
      { lock: false, sleep: true },
      'AppRafter is told when the computer sleeps, not when the screen locks.',
    ],
  ])(
    '…on, naming what is missing, when only one half is told (%o)',
    async (sessionEvents, note) => {
      await open(appInfo({ sessionEvents }));
      expect(sleepSwitch().disabled).toBe(false);
      expect(sleepRow().textContent).toContain(note);
    },
  );

  test('…and off with the lock, whatever the computer tells: the A1 rule', async () => {
    stored = settings({ lockEnabled: false });
    await open(appInfo({ sessionEvents: { lock: true, sleep: false } }));
    expect(sleepSwitch().disabled).toBe(true);
    cleanup();
    await open(
      appInfo({ auth: authInfo({ available: false, method: null, unavailable: 'no_backend' }) }),
    );
    expect(sleepSwitch().disabled).toBe(true);
  });

  test('a session watch that answered late: the row follows the read Settings makes', async () => {
    // The first read is the gate's, at start; the watch has said nothing yet.
    info = appInfo({ sessionEvents: { lock: false, sleep: false } });
    later = appInfo({ sessionEvents: { lock: true, sleep: true } });
    await openInGate();
    await waitFor(() =>
      expect(sleepRow().textContent).toContain(
        'When the screen locks or the computer goes to sleep.',
      ),
    );
    expect(reads()).toBe(2);
  });

  test('the banner shows exactly when no system authentication is available', async () => {
    await open();
    const banner =
      'This computer offers no system authentication AppRafter can use, so the app lock is off.';
    expect(screen.queryByText(banner)).toBeNull();
    cleanup();
    await open(
      appInfo({ auth: authInfo({ available: false, method: null, unavailable: 'no_backend' }) }),
    );
    expect(screen.getByText(banner)).toBeDefined();
  });

  test('a refused save puts the control back and says why', async () => {
    stored = settings({ lockEnabled: false });
    refuse = DESKTOP_ERROR_CODES.AUTH_UNAVAILABLE;
    const { user } = await open();
    const master = screen.getByRole('switch', { name: 'Require unlock' });
    await user.click(master);
    await waitFor(() => expect(master.getAttribute('aria-checked')).toBe('false'));
    const status = screen.getByRole('status');
    expect(status.textContent).toContain('No system authentication.');
    // Announced: the modal leaves the live region out of what it makes inert.
    expect(status.closest('[inert]')).toBeNull();
  });

  test('with no system authentication the lock shows as it is: off, and nothing to switch', async () => {
    stored = settings({ lockEnabled: true });
    await open(
      appInfo({ auth: authInfo({ available: false, method: null, unavailable: 'no_backend' }) }),
    );
    const master = screen.getByRole('switch', { name: 'Require unlock' }) as HTMLButtonElement;
    expect(master.getAttribute('aria-checked')).toBe('false');
    expect(master.disabled).toBe(true);
    expect(
      (screen.getByRole('switch', { name: 'Lock when the app starts' }) as HTMLButtonElement)
        .disabled,
    ).toBe(true);
    for (const radio of within(
      screen.getByRole('radiogroup', { name: 'Auto-lock after inactivity' }),
    ).getAllByRole('radio')) {
      expect((radio as HTMLButtonElement).disabled).toBe(true);
    }
    expect((screen.getByRole('button', { name: 'Lock' }) as HTMLButtonElement).disabled).toBe(true);
  });

  test('a refused save, then another change: both end on what Rust holds, plus the change', async () => {
    stored = settings({ lockEnabled: false, theme: 'dark' });
    holding = true;
    const { user } = await open();
    await user.click(screen.getByRole('switch', { name: 'Require unlock' }));
    await user.click(screen.getByRole('radio', { name: 'Light' }));
    await answerHeld(2);
    expect(stored).toEqual(settings({ lockEnabled: false, theme: 'light' }));
    expect(
      screen.getByRole('switch', { name: 'Require unlock' }).getAttribute('aria-checked'),
    ).toBe('false');
    expect(screen.getByRole('radio', { name: 'Light' }).getAttribute('aria-checked')).toBe('true');
    expect(screen.getByRole('status').textContent).toContain('No system authentication.');
    // The refusal is not undone from a snapshot: the settings are read again.
    expect(calls.filter((c) => c.cmd === 'settings_get').length).toBe(2);
  });

  test('a save waiting behind another never carries a later save’s change', async () => {
    stored = settings({ lockEnabled: false, theme: 'dark' });
    holding = true;
    const { user } = await open();
    await user.click(screen.getByRole('radio', { name: 'Light' }));
    await user.click(screen.getByRole('radio', { name: 'System' }));
    await user.click(screen.getByRole('switch', { name: 'Require unlock' }));
    await answerHeld(3);
    // The lock was refused; the theme the owner picked before it was not dragged down with it.
    expect(stored).toEqual(settings({ lockEnabled: false, theme: 'system' }));
    expect(saved().map((s) => [s.theme, s.lockEnabled])).toEqual([
      ['light', false],
      ['system', false],
      ['system', true],
    ]);
  });

  test('two quick choices, whatever order Rust would answer them in: the last one wins', async () => {
    stored = settings({ autoLock: '10' });
    holding = true;
    const { user } = await open();
    await user.click(screen.getByRole('radio', { name: '5 min' }));
    await user.click(screen.getByRole('radio', { name: '30 min' }));
    // Optimistic meanwhile: the dialog shows the last choice at once.
    expect(screen.getByRole('radio', { name: '30 min' }).getAttribute('aria-checked')).toBe('true');
    await answerHeld(2);
    expect(stored.autoLock).toBe('30');
    expect(screen.getByRole('radio', { name: '30 min' }).getAttribute('aria-checked')).toBe('true');
    // One at a time, each from the settings Rust confirmed plus its own change.
    expect(saved().map((s) => s.autoLock)).toEqual(['5', '30']);
  });

  test('copy follows the OS and its authentication', async () => {
    await open(appInfo({ os: 'macos', auth: authInfo({ method: 'mac_local_authentication' }) }));
    expect(screen.getByText('System follows the macOS appearance.')).toBeDefined();
    expect(
      screen.getByText('Ask for Touch ID or your Mac password before showing any cluster.'),
    ).toBeDefined();
    expect(screen.getByText('Also ⌘L.')).toBeDefined();
  });

  test.each(['macos', 'windows'] as const)(
    '%s: the note claims no OS permission result (WI-995 binds the live status at the gate)',
    async (os) => {
      await open(appInfo({ os }));
      // This bare dialog has no gate-provided port: macOS shows the neutral note here (the live
      // status is proven with the binding in App.test.tsx), Windows keeps its own words.
      expect(screen.getByRole('note').textContent).toBe(
        os === 'macos'
          ? 'Notification permission has not been checked.'
          : 'Windows controls banner display. Delivery from an installed copy of AppRafter has not yet been verified.',
      );
    },
  );

  test('Lock now locks; About shows the versions and opens the links', async () => {
    const { user } = await open();
    await user.click(screen.getByRole('button', { name: 'Lock' }));
    expect(calls.map((c) => c.cmd)).toContain('lock_now');
    expect(screen.getByText('AppRafter Desktop 0.1.0 · core 0.2.80')).toBeDefined();
    await user.click(screen.getByRole('button', { name: 'Docs' }));
    expect(calls.find((c) => c.cmd === 'plugin:opener|open_url')?.args.url).toBe(
      'https://docs.apprafter.dev',
    );
  });

  test('About: This computer reads whoami without a ping', async () => {
    await open();
    expect(await screen.findByText('CLI default: prod-eu · hetzner-cloud · nbg1')).toBeDefined();
    expect(screen.getByText('Not checked yet')).toBeDefined();
    expect(calls.map((c) => c.cmd)).not.toContain('op_start_whoami');
  });

  test('About: Show opens the toolchain above Settings, which goes inert; Esc closes only it', async () => {
    const { user, onClose } = await open();
    const settingsDialog = screen.getByRole('dialog', { name: 'Settings' });
    const toolchainRow = screen.getByText('Toolchain').closest('.row') as HTMLElement;
    await user.click(within(toolchainRow).getByRole('button', { name: 'Show' }));
    const toolchain = await screen.findByRole('dialog', { name: 'Toolchain' });
    expect(await within(toolchain).findByText('Client Version: v1.34.1')).toBeDefined();
    // Siblings, so the toolchain's layer covers the window and Settings cannot be reached.
    expect(settingsDialog.isConnected).toBe(true);
    expect(settingsDialog.closest('.modal-layer')?.hasAttribute('inert')).toBe(true);
    expect(settingsDialog.contains(toolchain)).toBe(false);
    await user.keyboard('{Escape}');
    expect(screen.queryByRole('dialog', { name: 'Toolchain' })).toBeNull();
    expect(screen.getByRole('dialog', { name: 'Settings' })).toBeDefined();
    expect(settingsDialog.closest('.modal-layer')?.hasAttribute('inert')).toBe(false);
    expect(onClose).not.toHaveBeenCalled();
  });

  test('opening Settings reads app_info again: what it says may have changed since', async () => {
    await openInGate();
    await waitFor(() => expect(reads()).toBe(2));
  });

  test('a notice about the settings file is shown when Rust has one', async () => {
    await open(appInfo({ settingsNotice: 'settings.json is newer than this app; using defaults' }));
    expect(screen.getByText('settings.json is newer than this app; using defaults')).toBeDefined();
  });

  test('the Security row asks for the Security page: the store’s protection is there (WI-476)', async () => {
    const { user, onSecurity } = await open();
    expect(screen.getByText('Target store protection')).toBeDefined();
    await user.click(screen.getByRole('button', { name: 'Open Security' }));
    expect(onSecurity).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole('button', { name: 'Protect…' })).toBeNull();
  });

  test.each(STORE_PROBLEMS)(
    'a store whose lock state cannot be used: the Security row says so (%s)',
    async (_state, secrets) => {
      await open(appInfo({ secrets }));
      expect(
        screen.getByText(
          "This target store's lock state cannot be used: the Security page says why.",
        ),
      ).toBeDefined();
    },
  );

  // The controller's decision on critic M7 (WI-475): the row says what is wrong, and where.
  test.each(STORE_NOT_PRIVATE)(
    'a store other accounts can change: the Security row says so (%s)',
    async (_state, secrets) => {
      await open(appInfo({ secrets }));
      expect(
        screen.getByText(
          'Other accounts on this computer can change this target store: the Security page says how to fix it.',
        ),
      ).toBeDefined();
    },
  );

  test('an interrupted run: the Security row says where it finishes', async () => {
    const files = appInfo().secrets;
    await open(appInfo({ secrets: { ...files, mode: 'locking', protected: true } }));
    expect(
      screen.getByText(
        "Changing this target store's protection was interrupted: the Security page offers to finish it.",
      ),
    ).toBeDefined();
  });
});
