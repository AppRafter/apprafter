// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The actual App — RevealWindow, WindowVisibilityHost, gates, LockGate, Shell — over the real
// typed API and the browser IPC mock (WI-819): one target's Notifications switch lives on the
// real Target screen, reads the Shell-owned notifier entry the bell already owns (no second
// listener, no poller), and saves through the native `notifier_set_target` — the ack and the
// pulse hint's read-back decide what the switch shows, with no optimistic flip. Browserproof
// only: no native GUI or restart claim.
import { afterEach, beforeEach, describe, expect, test } from 'bun:test';
import { emit } from '@tauri-apps/api/event';
import { clearMocks } from '@tauri-apps/api/mocks';
import { act, cleanup, render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { App } from '../App';
import { WINDOW_VISIBILITY } from '../ipc/generated/events';
import type { WindowVisibility } from '../ipc/generated/WindowVisibility';
import { installMockIpc } from '../ipc/mock';
import { resetOperations } from '../ipc/operations';
import { resetWindowVisibility } from '../state/windowVisibility';
import { settleIpc } from '../test/settle';

let sent: Record<string, unknown>[] = [];

/** Records every `notifier_set_target` after the mock installed. */
function interceptSetTarget(): void {
  const internals = (
    window as unknown as {
      __TAURI_INTERNALS__: { invoke: (cmd: string, args?: unknown, options?: unknown) => unknown };
    }
  ).__TAURI_INTERNALS__;
  const invoke = internals.invoke;
  internals.invoke = (cmd: string, args?: unknown, options?: unknown) => {
    if (cmd === 'notifier_set_target') sent.push({ ...(args as Record<string, unknown>) });
    return invoke(cmd, args, options);
  };
}

beforeEach(() => {
  resetWindowVisibility();
  sent = [];
  installMockIpc({ opDelayMs: 0 });
  interceptSetTarget();
});

afterEach(async () => {
  cleanup();
  await settleIpc();
  resetOperations();
  clearMocks();
});

async function setVisible(visible: boolean): Promise<void> {
  await act(async () => {
    await emit(WINDOW_VISIBILITY, { visible, minimized: null } satisfies WindowVisibility);
  });
}

const switchOf = () => screen.getByRole('switch', { name: 'Notifications' }) as HTMLButtonElement;

describe('the target Notifications switch in the actual App (WI-819)', () => {
  test('the flip saves through the native command and the read-back decides the switch', async () => {
    render(<App />);
    await screen.findByRole('heading', { name: 'AppRafter is locked' });
    const user = userEvent.setup();
    await user.click(screen.getByRole('button', { name: 'Unlock' }));
    await screen.findByRole('heading', { level: 1, name: 'Open a cluster' });
    await setVisible(true);
    await user.click(screen.getByRole('button', { name: 'Open prod-eu' }));
    await screen.findByRole('heading', { level: 1, name: 'Overview' });
    // The tab's own Target section, through the sidebar's section nav.
    await user.click(screen.getByRole('button', { name: 'Target' }));
    await screen.findByRole('heading', { level: 1, name: 'Target' });
    // The producer's own per-target value, with the reported secrets mode's policy.
    await screen.findByText('Notification checks continue while the app is locked');
    expect(switchOf().getAttribute('aria-checked')).toBe('true');

    await user.click(switchOf());
    await waitForAria('false');
    expect(sent).toEqual([{ target: 'prod-eu', enabled: false }]);
    expect(switchOf().disabled).toBe(false);
  });
});

async function waitForAria(checked: 'true' | 'false'): Promise<void> {
  const deadline = Date.now() + 4_000;
  for (;;) {
    if (switchOf().getAttribute('aria-checked') === checked) return;
    if (Date.now() > deadline) {
      throw new Error(`the switch never reached ${checked}`);
    }
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 0));
    });
  }
}
