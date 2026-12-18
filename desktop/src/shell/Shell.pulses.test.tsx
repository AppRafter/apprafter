// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The real Shell under the real LockGate over the genuine mock IPC (WI-839): the ONE
// Shell-owned notifier query feeds both the Targets cards and the tab strip through props.
// What the state-layer and screen tests cannot see mounted: a native pulse change reaches
// cards and tabs alike through exactly one refetch of that single query, nobody else
// subscribes to the pulse hint, a pending pre-lock answer can neither show nor leak into the
// next session's props, and a stale late answer that resolves into a dead session touches
// nothing. The hidden Targets view's card is read at DOM level, as an <Activity> hides it.
import { afterEach, beforeEach, describe, expect, test } from 'bun:test';
import { QueryClientProvider } from '@tanstack/react-query';
import { emit } from '@tauri-apps/api/event';
import { clearMocks } from '@tauri-apps/api/mocks';
import { act, cleanup, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { ToastProvider } from '../components/Toast';
import { resetEndedAway } from '../ipc/away';
import { PULSE_CHANGED } from '../ipc/generated/events';
import type { NotifierInfo } from '../ipc/generated/NotifierInfo';
import { installMockIpc, mockD5State } from '../ipc/mock';
import { resetOperations } from '../ipc/operations';
import { PlatformContext } from '../state/platform';
import { createQueryClient } from '../state/queryClient';
import { resetWindowVisibility } from '../state/windowVisibility';
import { appInfo } from '../test/fixtures';
import { settleIpc, until } from '../test/settle';
import { LockGate } from './LockGate';
import { Shell } from './Shell';

const OFF = 'Notifications off · Health unavailable';
/** The mock's delivered pulse for every store target: it answered, but health unknown. */
const DELIVERED = 'Health unavailable';

/** The dot of the named target's card, read at DOM level (the view may sit hidden). */
const cardDot = (name: string): Element | null =>
  Array.from(document.querySelectorAll('article.target-card'))
    .find((card) => card.querySelector('.target-card-name')?.textContent === name)
    ?.querySelector('.dot') ?? null;

const cardBadge = (name: string): Element | null =>
  Array.from(document.querySelectorAll('article.target-card'))
    .find((card) => card.querySelector('.target-card-name')?.textContent === name)
    ?.querySelector('.badge') ?? null;

const calls: { cmd: string; event: string | null }[] = [];
let askWhileLocked = 0;
let locked = false;
let holdNext = false;
let release: ((value: NotifierInfo) => void) | null = null;

/** Records every invoke and can hold one notifier_info ask for a test. */
function interceptInvoke(): void {
  const internals = (
    window as unknown as {
      __TAURI_INTERNALS__: { invoke: (cmd: string, args?: unknown, options?: unknown) => unknown };
    }
  ).__TAURI_INTERNALS__;
  const invoke = internals.invoke;
  internals.invoke = (cmd, args, options) => {
    const event =
      cmd === 'plugin:event|listen'
        ? String((args as { event?: unknown } | undefined)?.event ?? '')
        : null;
    calls.push({ cmd, event });
    if (cmd === 'notifier_info') {
      if (locked) askWhileLocked += 1;
      if (holdNext) {
        holdNext = false;
        return new Promise<NotifierInfo>((resolve) => {
          release = resolve;
        });
      }
    }
    return invoke(cmd, args, options);
  };
}

const count = (cmd: string) => calls.filter((entry) => entry.cmd === cmd).length;
const pulseListeners = () =>
  calls.filter((entry) => entry.cmd === 'plugin:event|listen' && entry.event === PULSE_CHANGED)
    .length;

/** An answer the producer has moved past: it says enabled, the truth is off. */
const staleAnswer = (): NotifierInfo => ({
  state: { status: 'running' },
  targets: [
    {
      target: 'prod-eu',
      health: 'unknown',
      approvals: null,
      approvalsUnknownReason: null,
      reach: null,
      platformVersion: null,
      checkedAt: null,
      lastContact: null,
      nextCheck: null,
      enabled: true,
    },
  ],
});

describe('the Shell pulses: one query, both surfaces (WI-839)', () => {
  beforeEach(() => {
    calls.length = 0;
    askWhileLocked = 0;
    locked = false;
    holdNext = false;
    release = null;
    // No OS word belongs to this file: another file's emitted visibility must not start
    // this harness's live reads — the pulse projection is all it asserts.
    resetWindowVisibility();
    installMockIpc({ opDelayMs: 0 });
    interceptInvoke();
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
    await screen.findByRole('heading', { name: 'AppRafter is locked' });
    const user = userEvent.setup();
    await user.click(screen.getByRole('button', { name: 'Unlock' }));
    return user;
  }

  test('a native pulse change reaches the card and its tab through one refetch, one listener', async () => {
    const user = await unlock();
    await user.click(await screen.findByRole('button', { name: 'Open prod-eu' }));
    // The one query answered for the session: card (view hidden) and tab say the same thing.
    // No window visibility has been reported here, so the tab's own live read never starts
    // and the pulse projection stands on both surfaces.
    await until('the delivered never-read pulse reaches card and tab', () => {
      const card = cardDot('prod-eu')?.getAttribute('aria-label');
      const tab = screen
        .getByRole('tab', { name: 'prod-eu' })
        .querySelector('.dot')
        ?.getAttribute('aria-label');
      return card === DELIVERED && tab === DELIVERED;
    });
    await settleIpc();
    const asksBefore = count('notifier_info');
    expect(asksBefore).toBeGreaterThanOrEqual(1);
    expect(pulseListeners()).toBe(1);
    // The native producer moves on; its hint drives the Shell's own query, alone.
    await act(async () => {
      mockD5State().toggles.set('prod-eu', false);
      await emit(PULSE_CHANGED, null);
    });
    await until('the notifications-off pulse reaches card and tab', () => {
      const card = cardDot('prod-eu')?.getAttribute('aria-label');
      const tab = screen
        .getByRole('tab', { name: 'prod-eu' })
        .querySelector('.dot')
        ?.getAttribute('aria-label');
      return card === OFF && tab === OFF;
    });
    await settleIpc();
    // One hint, one refetch: no child asked the notifier for itself.
    expect(count('notifier_info')).toBe(asksBefore + 1);
    expect(pulseListeners()).toBe(1);
    expect(cardBadge('prod-eu')?.getAttribute('title')).toBe('Approval count unavailable');
    expect(
      screen.getByRole('tab', { name: 'prod-eu' }).querySelector('.badge')?.getAttribute('title'),
    ).toBe('Approval count unavailable');
  });

  /** Resolve the held answer exactly once; a second attempt is a bug, not a no-op. */
  const resolveOnce = (resolved: { done: boolean }) => (value: NotifierInfo) => {
    if (resolved.done) throw new Error('the held answer was resolved twice');
    resolved.done = true;
    release?.(value);
  };

  // The real stale payload: it says notifications on, the producer's truth is off. The test
  // table resolves it at the two moments a leak could happen — while locked, and after the
  // fresh unlock has restored its own data. Each case arms and resolves its own held promise
  // exactly once.
  test.each(['while locked', 'after the fresh unlock'])(
    'a stale answer resolved %s cannot change the restored facts; nothing asks while locked',
    async (moment) => {
      const user = await unlock();
      await user.click(await screen.findByRole('button', { name: 'Open prod-eu' }));
      await until(
        'the session’s own answer shows',
        () => cardDot('prod-eu')?.getAttribute('aria-label') === DELIVERED,
      );
      // The hint's fresh read is held; the producer moves on behind it. The display stays at
      // the settled truth — the pending answer says nothing yet.
      holdNext = true;
      const resolved = { done: false };
      await act(async () => {
        await emit(PULSE_CHANGED, null);
      });
      await waitFor(() => expect(release).not.toBeNull());
      await act(async () => {
        mockD5State().toggles.set('prod-eu', false);
      });
      await settleIpc();
      expect(cardDot('prod-eu')?.getAttribute('aria-label')).toBe(DELIVERED);
      // The lock retires the owner: the pending read is cancelled, nothing asks while locked.
      await user.click(screen.getByRole('button', { name: 'Lock Ctrl+L' }));
      await screen.findByRole('heading', { name: 'AppRafter is locked' });
      locked = true;
      if (moment === 'while locked') {
        await act(async () => {
          resolveOnce(resolved)(staleAnswer());
          await settleIpc();
        });
      }
      expect(askWhileLocked).toBe(0);
      // The next unlock is a new session: it asks for itself and shows the producer's truth.
      locked = false;
      await user.click(screen.getByRole('button', { name: 'Unlock' }));
      await until(
        'the new session’s own answer shows',
        () => cardDot('prod-eu')?.getAttribute('aria-label') === OFF,
      );
      // The unlock reset the session: the tab is gone; reopening it rides the same one answer.
      await user.click(await screen.findByRole('button', { name: 'Open prod-eu' }));
      await until(
        'the reopened tab shows the fresh truth',
        () =>
          screen
            .getByRole('tab', { name: 'prod-eu' })
            .querySelector('.dot')
            ?.getAttribute('aria-label') === OFF,
      );
      if (moment === 'after the fresh unlock') {
        // The stale answer lands now, into the dead session, after fresh data was restored.
        await act(async () => {
          resolveOnce(resolved)(staleAnswer());
          await settleIpc();
        });
      }
      await settleIpc();
      // The stale payload (notifications on) never surfaces; the restored facts stand.
      expect(cardDot('prod-eu')?.getAttribute('aria-label')).toBe(OFF);
      expect(
        screen
          .getByRole('tab', { name: 'prod-eu' })
          .querySelector('.dot')
          ?.getAttribute('aria-label'),
      ).toBe(OFF);
      expect(resolved.done).toBe(true);
    },
    20000,
  );
});
