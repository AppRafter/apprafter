// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Settings › Tray (WI-901): controlled DOM tests for the unwired pure section. Every test
// drives explicit scalar props and the normal Settings fixture — no transport, no probe — and
// holds the copy to the exact sentences: unknown is never called unsupported, the caller's
// reason is echoed as given, the saved booleans survive capability loss without a save, and
// closing is never described as locking.
import { describe, expect, mock, test } from 'bun:test';
import { cleanup, render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import type { AutoLock } from '../../ipc/generated/AutoLock';
import type { Settings } from '../../ipc/generated/Settings';
import { notifierLockPolicyCopy } from '../../state/notifierCopy';
import { settings } from '../../test/fixtures';
import { type TrayCapability, TraySettings, type TraySettingsProps } from './TraySettings';

const COUNT_LABEL = 'Count in the tray icon';
const CLOSE_LABEL = 'Close to tray';
const COUNT_SUB = 'pending approvals across the targets AppRafter checks';
const UNKNOWN_DEFAULT = 'Whether this desktop can show a tray icon has not been checked.';
const FILES_LOCK = 'Checking continues while the app is locked.';
const PROTECTED_LOCK = 'Checking pauses while the app is locked and resumes when it unlocks.';
const NEVER_COPY =
  'Closing does not lock the app; auto-lock is set to Never, so the app is not locked on a timer.';
const timerCopy = (autoLock: AutoLock) =>
  `Closing does not lock the app; auto-lock locks it after ${autoLock} min without use.`;

function showTray(more: Partial<TraySettingsProps> = {}) {
  const onSave = mock((_change: Partial<Settings>) => {});
  const props: TraySettingsProps = {
    settings: settings(),
    mode: 'files',
    capability: { status: 'available' },
    onSave,
    ...more,
  };
  const view = render(<TraySettings {...props} />);
  return { user: userEvent.setup(), onSave, view, props };
}

const sw = (name: string) => screen.getByRole('switch', { name }) as HTMLButtonElement;
const savedOf = (onSave: ReturnType<typeof mock>) => onSave.mock.calls.map((call) => call[0]);

describe('TraySettings', () => {
  test('available: meaning subs and the saved booleans, both switches enabled', async () => {
    const { user, onSave } = showTray({
      settings: settings({ trayBadge: true, closeToTray: false }),
    });
    expect(screen.getByText(COUNT_SUB)).toBeDefined();
    expect(sw(COUNT_LABEL).disabled).toBe(false);
    expect(sw(CLOSE_LABEL).disabled).toBe(false);
    expect(sw(COUNT_LABEL).getAttribute('aria-checked')).toBe('true');
    expect(sw(CLOSE_LABEL).getAttribute('aria-checked')).toBe('false');
    await user.click(sw(COUNT_LABEL));
    await user.click(sw(CLOSE_LABEL));
    expect(savedOf(onSave)).toEqual([{ trayBadge: false }, { closeToTray: true }]);
  });

  test('files, 10 min: checking continues while locked, and closing locks nothing on a timer', () => {
    showTray({ settings: settings({ autoLock: '10' }) });
    expect(screen.getByText(`${FILES_LOCK} ${timerCopy('10')}`)).toBeDefined();
    expect(screen.queryByText(/locks the app when you close/)).toBeNull();
  });

  test('protected locked: checking pauses while locked and resumes on unlock', () => {
    showTray({ mode: 'locked', settings: settings({ autoLock: '10' }) });
    expect(screen.getByText(`${PROTECTED_LOCK} ${timerCopy('10')}`)).toBeDefined();
    expect(screen.queryByText(FILES_LOCK)).toBeNull();
  });

  test('5/10/30 name their minutes; Never promises no timer', () => {
    for (const autoLock of ['5', '10', '30'] as const) {
      showTray({ settings: settings({ autoLock }) });
      expect(screen.getByText(`${FILES_LOCK} ${timerCopy(autoLock)}`)).toBeDefined();
      expect(screen.queryByText(/Never/)).toBeNull();
      cleanup();
    }
    showTray({ settings: settings({ autoLock: 'never' }) });
    expect(screen.getByText(`${FILES_LOCK} ${NEVER_COPY}`)).toBeDefined();
    expect(screen.queryByText(/min without use/)).toBeNull();
  });

  test('transition modes keep the standing neutral policy, no files or protected lock claim', () => {
    for (const mode of ['locking', 'unlocking', 'rotating'] as const) {
      showTray({ mode, settings: settings({ autoLock: '10' }) });
      expect(screen.getByText(`${notifierLockPolicyCopy(mode)}. ${timerCopy('10')}`)).toBeDefined();
      expect(screen.queryByText(FILES_LOCK)).toBeNull();
      expect(screen.queryByText(PROTECTED_LOCK)).toBeNull();
      cleanup();
    }
  });

  test('saved true survives available→unknown→unavailable, and no capability step saves', async () => {
    const { user, onSave, view, props } = showTray({
      settings: settings({ trayBadge: true, closeToTray: true }),
    });
    await user.click(sw(COUNT_LABEL));
    expect(onSave).toHaveBeenCalledTimes(1);
    const steps: TrayCapability[] = [
      { status: 'unknown' },
      { status: 'unknown', reason: 'The tray has not been measured yet.' },
      { status: 'unavailable', reason: 'This desktop shows no tray icons' },
    ];
    for (const capability of steps) {
      view.rerender(<TraySettings {...props} capability={capability} />);
      expect(sw(COUNT_LABEL).disabled).toBe(true);
      expect(sw(CLOSE_LABEL).disabled).toBe(true);
      expect(sw(COUNT_LABEL).getAttribute('aria-checked')).toBe('true');
      expect(sw(CLOSE_LABEL).getAttribute('aria-checked')).toBe('true');
      await user.click(sw(COUNT_LABEL));
      await user.click(sw(CLOSE_LABEL));
    }
    expect(onSave).toHaveBeenCalledTimes(1);
  });

  test('unknown says not checked, with or without a reason, and never says unsupported', () => {
    showTray({ capability: { status: 'unknown' } });
    expect(screen.getAllByText(UNKNOWN_DEFAULT)).toHaveLength(2);
    expect(screen.queryByText(/unsupported|unavailable/)).toBeNull();
    cleanup();
    showTray({ capability: { status: 'unknown', reason: 'Not measured on this desktop yet.' } });
    expect(screen.getAllByText('Not measured on this desktop yet.')).toHaveLength(2);
    expect(screen.queryByText(UNKNOWN_DEFAULT)).toBeNull();
  });

  test('unavailable and unsupported show their own supplied reasons, no invented desktop name', () => {
    showTray({ capability: { status: 'unavailable', reason: 'The status area reports no tray' } });
    expect(screen.getAllByText('The status area reports no tray')).toHaveLength(2);
    expect(screen.queryByText(/GNOME|KDE|not been checked/)).toBeNull();
    cleanup();
    showTray({ capability: { status: 'unsupported', reason: 'No system tray is provided' } });
    expect(screen.getAllByText('No system tray is provided')).toHaveLength(2);
    expect(screen.queryByText(/The status area reports no tray|not been checked/)).toBeNull();
  });

  test('toggles never mutate the settings object, whatever the capability says', async () => {
    const saved = settings({ trayBadge: true, closeToTray: true });
    const asSaved = JSON.parse(JSON.stringify(saved)) as Settings;
    const { user, onSave } = showTray({
      settings: saved,
      capability: { status: 'unsupported', reason: 'No tray here' },
    });
    await user.click(sw(COUNT_LABEL));
    await user.click(sw(CLOSE_LABEL));
    expect(onSave).not.toHaveBeenCalled();
    expect(saved).toEqual(asSaved);
  });

  test('busy freezes the actual controls, not only the row', async () => {
    const { user, onSave } = showTray({ busy: true });
    expect(sw(COUNT_LABEL).disabled).toBe(true);
    expect(sw(CLOSE_LABEL).disabled).toBe(true);
    await user.click(sw(COUNT_LABEL));
    await user.click(sw(CLOSE_LABEL));
    expect(onSave).not.toHaveBeenCalled();
  });

  test('keyboard operation through the shared primitives', async () => {
    const { user, onSave } = showTray();
    sw(COUNT_LABEL).focus();
    await user.keyboard(' ');
    expect(onSave).toHaveBeenCalledWith({ trayBadge: false });
    sw(CLOSE_LABEL).focus();
    await user.keyboard('{Enter}');
    expect(onSave).toHaveBeenCalledWith({ closeToTray: false });
  });

  test('the only controls are the two switches: nothing probes, closes, hides or locks', () => {
    showTray({ capability: { status: 'unavailable', reason: 'No tray' } });
    expect(screen.queryAllByRole('button')).toEqual([]);
    expect(screen.queryByRole('note')).toBeNull();
    expect(screen.getAllByRole('switch')).toHaveLength(2);
  });
});
