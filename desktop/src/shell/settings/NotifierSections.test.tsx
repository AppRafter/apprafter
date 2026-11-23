// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Settings › Live data and Settings › Notifications (WI-790, O-d1; WI-985): controlled DOM
// tests. The sections are pure presentation, so every test drives explicit scalar UI props and
// the normal Settings fixture — no transport, no business notification records, no probes — and
// holds the copy to the exact approved sentences and the saved settings never rewritten or
// locally mutated. The notify section owns only the approval row (WI-985): the tray rows are
// TraySettings's, and the permission note is the caller's word, never a request.
import { describe, expect, mock, test } from 'bun:test';
import { cleanup, render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import type { SecretsMode } from '../../ipc/generated/SecretsMode';
import type { Settings } from '../../ipc/generated/Settings';
import { notifierLockPolicyCopy } from '../../state/notifierCopy';
import { settings } from '../../test/fixtures';
import { LiveDataSection, type LiveDataSectionProps } from './LiveDataSection';
import { NotificationsSection, type NotificationsSectionProps } from './NotificationsSection';

const MINIMIZE_UNSUPPORTED = 'This desktop does not tell apps when they are minimized';
const MINIMIZE_UNKNOWN = 'Whether this desktop reports minimized windows is not known.';
const NOTIFY_SUB = 'notification when a MigrationPlan waits on a target AppRafter checks';
const NOT_WHILE_LOCKED = 'not while AppRafter is locked';
const PERMISSION_UNCHECKED = 'Notification permission has not been checked.';
const TRANSITION_MODES = ['locking', 'unlocking', 'rotating'] as const;
const REFRESH_LABELS = ['5 s', '15 s', '30 s', '60 s'] as const;

function showLive(more: Partial<LiveDataSectionProps> = {}) {
  const onSave = mock((_change: Partial<Settings>) => {});
  render(
    <LiveDataSection
      settings={settings()}
      mode="files"
      minimizeReporting="reported"
      onSave={onSave}
      {...more}
    />,
  );
  return { user: userEvent.setup(), onSave };
}

function showNotify(more: Partial<NotificationsSectionProps> = {}) {
  const onSave = mock((_change: Partial<Settings>) => {});
  render(
    <NotificationsSection
      settings={settings()}
      os="linux"
      mode="files"
      permissionNote={null}
      onSave={onSave}
      {...more}
    />,
  );
  return { user: userEvent.setup(), onSave };
}

const sw = (name: string) => screen.getByRole('switch', { name }) as HTMLButtonElement;
const radio = (name: string) => screen.getByRole('radio', { name }) as HTMLButtonElement;
const savedOf = (onSave: ReturnType<typeof mock>) => onSave.mock.calls.map((call) => call[0]);

describe('LiveDataSection', () => {
  test('Refresh every offers 5/15/30/60 s and saves exactly {refresh}', async () => {
    const { user, onSave } = showLive({ settings: settings({ refresh: '5' }) });
    for (const label of REFRESH_LABELS) expect(radio(label)).toBeDefined();
    expect(radio('5 s').getAttribute('aria-checked')).toBe('true');
    await user.click(radio('60 s'));
    expect(onSave).toHaveBeenCalledTimes(1);
    expect(onSave).toHaveBeenCalledWith({ refresh: '60' });
  });

  test('the refresh row says what the views poll: the screen you are looking at', () => {
    showLive();
    expect(screen.getByText('the screen you are looking at')).toBeDefined();
  });

  test('reported minimize, files: the notifier keeps checking every 60 s, also while locked', async () => {
    const { user, onSave } = showLive({
      mode: 'files',
      minimizeReporting: 'reported',
      settings: settings({ pauseHidden: true }),
    });
    expect(
      screen.getByText('the notifier keeps checking every 60 s, also while AppRafter is locked'),
    ).toBeDefined();
    await user.click(sw('Pause when minimized'));
    expect(onSave).toHaveBeenCalledTimes(1);
    expect(onSave).toHaveBeenCalledWith({ pauseHidden: false });
    // Controlled: the saved value is shown until a store round-trip changes it.
    expect(sw('Pause when minimized').getAttribute('aria-checked')).toBe('true');
  });

  test('reported minimize, protected locked: checking every 60 s while the app is unlocked', () => {
    showLive({ mode: 'locked', minimizeReporting: 'reported' });
    expect(
      screen.getByText('the notifier keeps checking every 60 s while AppRafter is unlocked'),
    ).toBeDefined();
  });

  test('minimize unsupported: disabled with the desktops own words, saved true preserved', async () => {
    const { user, onSave } = showLive({
      minimizeReporting: 'unsupported',
      settings: settings({ pauseHidden: true }),
    });
    const pause = sw('Pause when minimized');
    expect(pause.disabled).toBe(true);
    expect(pause.getAttribute('aria-checked')).toBe('true');
    expect(screen.getByText(MINIMIZE_UNSUPPORTED)).toBeDefined();
    await user.click(pause);
    expect(onSave).not.toHaveBeenCalled();
  });

  test('minimize unknown: disabled and honest, never called unsupported', async () => {
    const { user, onSave } = showLive({ minimizeReporting: 'unknown' });
    expect(sw('Pause when minimized').disabled).toBe(true);
    expect(screen.getByText(MINIMIZE_UNKNOWN)).toBeDefined();
    expect(screen.queryByText(MINIMIZE_UNSUPPORTED)).toBeNull();
    await user.click(sw('Pause when minimized'));
    expect(onSave).not.toHaveBeenCalled();
  });

  test('transition modes: the neutral policy copy, no 60 s promise and no historical gap', () => {
    for (const mode of TRANSITION_MODES) {
      showLive({ mode, minimizeReporting: 'reported' });
      expect(screen.getByText(notifierLockPolicyCopy(mode))).toBeDefined();
      expect(screen.queryByText(/every 60 s/)).toBeNull();
      expect(screen.queryByText(/AppRafter was (locked|not running)/)).toBeNull();
      cleanup();
    }
  });

  test('busy freezes the actual controls, not only the row', async () => {
    const { user, onSave } = showLive({ busy: true });
    expect(radio('5 s').disabled).toBe(true);
    expect(radio('60 s').disabled).toBe(true);
    expect(sw('Pause when minimized').disabled).toBe(true);
    await user.click(radio('60 s'));
    await user.click(sw('Pause when minimized'));
    expect(onSave).not.toHaveBeenCalled();
  });

  test('the saved values stay displayed, and toggles never mutate the settings object', async () => {
    const saved = settings({ refresh: '30', pauseHidden: false });
    const asSaved = JSON.parse(JSON.stringify(saved)) as Settings;
    const { user, onSave } = showLive({ settings: saved });
    expect(radio('30 s').getAttribute('aria-checked')).toBe('true');
    expect(sw('Pause when minimized').getAttribute('aria-checked')).toBe('false');
    await user.click(sw('Pause when minimized'));
    await user.click(radio('15 s'));
    expect(savedOf(onSave)).toEqual([{ pauseHidden: true }, { refresh: '15' }]);
    expect(saved).toEqual(asSaved);
  });

  test('keyboard operation through the shared primitives', async () => {
    const { user, onSave } = showLive({ settings: settings({ refresh: '5' }) });
    radio('5 s').focus();
    await user.keyboard('{ArrowRight}');
    expect(onSave).toHaveBeenCalledWith({ refresh: '15' });
    sw('Pause when minimized').focus();
    await user.keyboard('{Enter}');
    expect(onSave).toHaveBeenCalledWith({ pauseHidden: false });
  });
});

describe('NotificationsSection', () => {
  test('the notify sub names the OS from the prop; files claims no lock pause', () => {
    showNotify({ os: 'windows' });
    expect(screen.getByText(`Windows ${NOTIFY_SUB}`)).toBeDefined();
    expect(screen.queryByText(NOT_WHILE_LOCKED)).toBeNull();
    cleanup();
    showNotify({ os: 'macos' });
    expect(screen.getByText(`macOS ${NOTIFY_SUB}`)).toBeDefined();
    cleanup();
    showNotify({ os: 'linux', settings: settings({ osNotify: true }) });
    expect(screen.getByText(`Linux ${NOTIFY_SUB}`)).toBeDefined();
    expect(screen.queryByText(NOT_WHILE_LOCKED)).toBeNull();
  });

  test('protected locked: the notify sub adds the lock caveat', () => {
    showNotify({ mode: 'locked', os: 'linux' });
    expect(screen.getByText(`Linux ${NOTIFY_SUB}; ${NOT_WHILE_LOCKED}`)).toBeDefined();
  });

  test('the notify row toggles only through onSave, with no local checked mutation', async () => {
    const { user, onSave } = showNotify({ settings: settings({ osNotify: true }) });
    await user.click(sw('Notify about new approvals'));
    expect(onSave).toHaveBeenCalledTimes(1);
    expect(onSave).toHaveBeenCalledWith({ osNotify: false });
    expect(sw('Notify about new approvals').getAttribute('aria-checked')).toBe('true');
  });

  test('the permission note: null is the neutral note, a caller note is shown as given', async () => {
    const { user, onSave } = showNotify();
    const note = screen.getByRole('note');
    expect(note.textContent).toBe(PERMISSION_UNCHECKED);
    expect(screen.queryByRole('button', { name: PERMISSION_UNCHECKED })).toBeNull();
    await user.click(note);
    expect(onSave).not.toHaveBeenCalled();
    cleanup();
    showNotify({ permissionNote: 'The system has refused notifications.' });
    expect(screen.getByRole('note').textContent).toBe('The system has refused notifications.');
  });

  test('the tray rows are TraySettings\u2019s alone: the section has the one notify switch and no tray control (WI-985)', () => {
    showNotify({ settings: settings({ trayBadge: true, closeToTray: true }) });
    expect(screen.queryByRole('switch', { name: 'Count in the tray icon' })).toBeNull();
    expect(screen.queryByRole('switch', { name: 'Close to tray' })).toBeNull();
    expect(screen.getAllByRole('switch')).toHaveLength(1);
    expect(screen.queryByText(/tray/i)).toBeNull();
  });

  test('transition modes: the neutral policy copy for notify, nothing of running', () => {
    for (const mode of TRANSITION_MODES) {
      showNotify({ mode, os: 'windows' });
      expect(screen.getAllByText(notifierLockPolicyCopy(mode))).toHaveLength(1);
      expect(screen.queryByText(NOTIFY_SUB)).toBeNull();
      expect(screen.queryByText(NOT_WHILE_LOCKED)).toBeNull();
      cleanup();
    }
  });

  test('busy freezes the actual control, not only the row', async () => {
    const { user, onSave } = showNotify({ busy: true });
    expect(sw('Notify about new approvals').disabled).toBe(true);
    await user.click(sw('Notify about new approvals'));
    expect(onSave).not.toHaveBeenCalled();
  });

  test('toggles never mutate the settings object', async () => {
    const saved = settings({ osNotify: true });
    const asSaved = JSON.parse(JSON.stringify(saved)) as Settings;
    const { user, onSave } = showNotify({ settings: saved });
    await user.click(sw('Notify about new approvals'));
    expect(savedOf(onSave)).toEqual([{ osNotify: false }]);
    expect(saved).toEqual(asSaved);
  });

  test('keyboard operation through the shared primitives', async () => {
    const { user, onSave } = showNotify();
    sw('Notify about new approvals').focus();
    await user.keyboard(' ');
    expect(onSave).toHaveBeenCalledWith({ osNotify: false });
  });

  test('the only control is the notify switch: nothing asks for permission or acts on the tray', () => {
    showNotify();
    expect(screen.queryAllByRole('button')).toEqual([]);
    expect(screen.getAllByRole('switch')).toHaveLength(1);
  });
});

describe('both sections', () => {
  test('the secrets mode never turns a UI row into a running-state claim', () => {
    for (const mode of [
      'files',
      'locked',
      ...TRANSITION_MODES,
    ] as const satisfies readonly SecretsMode[]) {
      showLive({ mode });
      expect(screen.queryByText(/is currently (locked|running|paused)/)).toBeNull();
      cleanup();
      showNotify({ mode });
      expect(screen.queryByText(/is currently (locked|running|paused)/)).toBeNull();
      cleanup();
    }
  });
});
