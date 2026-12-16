// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The first-close notice (WI-907): controlled DOM tests for the pure, unwired dialog. Every test
// drives explicit scalar props and the normal Settings fixture — no IPC, no probe, no native call
// — and holds the copy to the exact sentences in every state: closing hides and never locks or
// changes a held key, a locked app stays locked, an idle period is named but never promised as
// minutes remaining, Never and App-lock-off promise no timer, checking follows the secrets mode
// and a protection change in flight promises nothing, and the marker wraps the whole notice so a
// later LockGate change can keep the answer out of the idle timer.
import { describe, expect, mock, test } from 'bun:test';
import { cleanup, render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import type { Settings } from '../ipc/generated/Settings';
import type { UiError } from '../ipc/generated/UiError';
import { settings } from '../test/fixtures';
import { TrayCloseNotice, type TrayCloseNoticeProps } from './TrayCloseNotice';

const TITLE = 'Keep AppRafter running in the tray';
const KEEP_RUNNING = 'Keep running';
const CANCEL = 'Cancel';
const HIDE_QUIT =
  'Closing this window hides AppRafter to the tray; the app keeps running. Open the window again from the tray icon. Quit in the tray menu exits the app completely.';
const CHOICE_COPY =
  'Keep running only says you want close-to-tray: the window hides on close only if a tray is really available on this desktop. Neither choice changes any setting.';
const LOCKED_COPY =
  'AppRafter is locked right now and stays locked in the tray: closing the window neither locks nor unlocks the app.';
const UNLOCKED_STAYS =
  'AppRafter is unlocked and stays unlocked: closing the window neither locks the app nor changes the key it holds.';
const timerCopy = (autoLock: string) =>
  `Auto-lock stays on: after ${autoLock} min without use the app locks itself, hidden or not.`;
const NEVER_COPY = 'Auto-lock is set to Never, so nothing locks the app on a timer.';
const LOCK_OFF_COPY = 'App lock is off, so nothing locks the app on a timer.';
const FILES_CHECK = 'Checking continues while the app is locked.';
const PAUSED_CHECK = 'Checking pauses while the app is locked and resumes when it unlocks.';
const TRANSITION_CHECK =
  'This store is changing its protection; whether checking continues while the app is locked depends on the store.';

const REPLY_ERROR: UiError = {
  code: 'apprafter::tray::reply_failed',
  message: 'The tray did not take the answer.',
  help: null,
  causes: [],
  fields: {},
};

function showNotice(more: Partial<TrayCloseNoticeProps> = {}) {
  const onContinue = mock(() => {});
  const onCancel = mock(() => {});
  const props: TrayCloseNoticeProps = {
    settings: settings(),
    mode: 'files',
    locked: false,
    onContinue,
    onCancel,
    ...more,
  };
  const view = render(<TrayCloseNotice {...props} />);
  return { user: userEvent.setup(), onContinue, onCancel, view, props };
}

const button = (name: string) => screen.getByRole('button', { name });
const marker = () => document.querySelector<HTMLElement>('[data-tray-close-notice]');

describe('TrayCloseNotice', () => {
  test('is a modal dialog named by its title, and the marker wraps all of the notice and only it', () => {
    showNotice({ locked: true });
    const dialog = screen.getByRole('dialog', { name: TITLE });
    expect(dialog.getAttribute('aria-modal')).toBe('true');
    const marked = marker();
    expect(dialog.contains(marked)).toBe(true);
    expect(marked).not.toBe(dialog);
    expect(marked?.textContent).toContain(TITLE);
    expect(marked?.textContent).toContain(HIDE_QUIT);
    expect(marked?.contains(button(KEEP_RUNNING))).toBe(true);
    expect(marked?.contains(button(CANCEL))).toBe(true);
    // Narrow: every control of the notice sits inside the marker, and the dialog holds no other.
    expect(screen.getAllByRole('button')).toHaveLength(2);
  });

  test('Keep running continues, Cancel cancels, and Enter on the focused button works', async () => {
    const { user, onContinue, onCancel } = showNotice({ mode: 'locked' });
    await user.click(button(KEEP_RUNNING));
    expect(onContinue).toHaveBeenCalledTimes(1);
    expect(onCancel).not.toHaveBeenCalled();
    button(KEEP_RUNNING).focus();
    await user.keyboard('{Enter}');
    expect(onContinue).toHaveBeenCalledTimes(2);
    await user.click(button(CANCEL));
    expect(onCancel).toHaveBeenCalledTimes(1);
  });

  test('Esc and a backdrop click cancel; a click inside the dialog does not', async () => {
    const { user, onCancel, onContinue } = showNotice();
    await user.click(screen.getByRole('dialog'));
    expect(onCancel).not.toHaveBeenCalled();
    await user.click(document.querySelector('.modal-layer') as HTMLElement);
    expect(onCancel).toHaveBeenCalledTimes(1);
    expect(onContinue).not.toHaveBeenCalled();
    cleanup();
    const again = showNotice();
    await again.user.keyboard('{Escape}');
    expect(again.onCancel).toHaveBeenCalledTimes(1);
  });

  test('busy cannot continue: both buttons refuse, Esc does nothing, and no callback fires', async () => {
    const { user, onContinue, onCancel } = showNotice({ busy: true });
    expect(button(KEEP_RUNNING).getAttribute('aria-disabled')).toBe('true');
    expect((button(CANCEL) as HTMLButtonElement).disabled).toBe(true);
    await user.click(button(KEEP_RUNNING));
    await user.click(button(CANCEL));
    await user.keyboard('{Escape}');
    expect(onContinue).not.toHaveBeenCalled();
    expect(onCancel).not.toHaveBeenCalled();
  });

  test('pendingContinue refuses only Continue: Cancel and Esc stay callable (WI-898)', async () => {
    const { user, onContinue, onCancel } = showNotice({ pendingContinue: true });
    expect(button(KEEP_RUNNING).getAttribute('aria-disabled')).toBe('true');
    expect((button(CANCEL) as HTMLButtonElement).disabled).toBe(false);
    await user.click(button(KEEP_RUNNING));
    expect(onContinue).not.toHaveBeenCalled();
    // The close can still be taken back while the first answer waits.
    await user.click(button(CANCEL));
    expect(onCancel).toHaveBeenCalledTimes(1);
    expect(onContinue).not.toHaveBeenCalled();
    cleanup();
    const again = showNotice({ pendingContinue: true });
    await again.user.keyboard('{Escape}');
    expect(again.onCancel).toHaveBeenCalledTimes(1);
    expect(again.onContinue).not.toHaveBeenCalled();
  });

  test('with neither busy nor pendingContinue, both buttons work as before', async () => {
    const { user, onContinue, onCancel } = showNotice({ pendingContinue: false });
    expect(button(KEEP_RUNNING).getAttribute('aria-disabled')).toBeNull();
    expect((button(CANCEL) as HTMLButtonElement).disabled).toBe(false);
    await user.click(button(KEEP_RUNNING));
    expect(onContinue).toHaveBeenCalledTimes(1);
    await user.click(button(CANCEL));
    expect(onCancel).toHaveBeenCalledTimes(1);
  });

  test('a failed reply shows as the alert it is, and the buttons keep working', async () => {
    const { user, onContinue } = showNotice({ error: REPLY_ERROR });
    expect(screen.getByRole('alert').textContent).toContain(REPLY_ERROR.message);
    expect(screen.getByText(REPLY_ERROR.message)).toBeDefined();
    await user.click(button(KEEP_RUNNING));
    expect(onContinue).toHaveBeenCalledTimes(1);
  });

  test('hiding vs quitting: the tray reopening and the Quit exit are named; availability is never claimed', () => {
    showNotice();
    expect(screen.getByText(HIDE_QUIT)).toBeDefined();
    expect(screen.getByText(CHOICE_COPY)).toBeDefined();
    expect(screen.queryByText(/the tray is available|tray icons are present/)).toBeNull();
    expect(screen.queryByText(/takes the focus|has the focus/)).toBeNull();
  });

  test('already locked: it stays locked, closing neither locks nor unlocks, and no timer is named', () => {
    showNotice({ locked: true, settings: settings({ autoLock: '10', lockEnabled: true }) });
    expect(screen.getByText(LOCKED_COPY)).toBeDefined();
    expect(screen.queryByText(/min without use/)).toBeNull();
    expect(screen.queryByText(/stays unlocked/)).toBeNull();
  });

  test('unlocked with a timer: 5/10/30 name their idle period, never minutes remaining', () => {
    for (const autoLock of ['5', '10', '30'] as const) {
      showNotice({ settings: settings({ autoLock }) });
      expect(screen.getByText(`${UNLOCKED_STAYS} ${timerCopy(autoLock)}`)).toBeDefined();
      expect(screen.queryByText(/remaining|left before|starts now/)).toBeNull();
      cleanup();
    }
  });

  test('unlocked with Never, and with App lock off while a period is still set: no timer, promised', () => {
    showNotice({ settings: settings({ autoLock: 'never' }) });
    expect(screen.getByText(`${UNLOCKED_STAYS} ${NEVER_COPY}`)).toBeDefined();
    expect(screen.queryByText(/min without use/)).toBeNull();
    cleanup();
    showNotice({ settings: settings({ lockEnabled: false, autoLock: '30' }) });
    expect(screen.getByText(`${UNLOCKED_STAYS} ${LOCK_OFF_COPY}`)).toBeDefined();
    expect(screen.queryByText(/min without use/)).toBeNull();
  });

  test('files mode: checking continues while locked; protected mode: it pauses and resumes on unlock', () => {
    showNotice({ mode: 'files' });
    expect(screen.getByText(FILES_CHECK)).toBeDefined();
    expect(screen.queryByText(PAUSED_CHECK)).toBeNull();
    cleanup();
    showNotice({ mode: 'locked' });
    expect(screen.getByText(PAUSED_CHECK)).toBeDefined();
    expect(screen.queryByText(FILES_CHECK)).toBeNull();
  });

  test('a protection change in flight promises nothing about continued checking', () => {
    for (const mode of ['locking', 'unlocking', 'rotating'] as const) {
      showNotice({ mode });
      expect(screen.getByText(TRANSITION_CHECK)).toBeDefined();
      expect(screen.queryByText(FILES_CHECK)).toBeNull();
      expect(screen.queryByText(PAUSED_CHECK)).toBeNull();
      cleanup();
    }
  });

  test('the notice writes nothing: both answers touch neither the settings object nor anything else', async () => {
    const saved = settings({ lockEnabled: true, autoLock: '30' });
    const asSaved = JSON.parse(JSON.stringify(saved)) as Settings;
    const { user, onContinue, onCancel } = showNotice({ settings: saved, mode: 'locked' });
    await user.click(button(KEEP_RUNNING));
    await user.click(button(CANCEL));
    expect(onContinue).toHaveBeenCalledTimes(1);
    expect(onCancel).toHaveBeenCalledTimes(1);
    expect(saved).toEqual(asSaved);
    expect(screen.queryAllByRole('switch')).toEqual([]);
    expect(screen.queryAllByRole('textbox')).toEqual([]);
  });
});
