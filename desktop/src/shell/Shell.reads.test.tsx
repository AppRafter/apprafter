// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The actual App — RevealWindow, WindowVisibilityHost, PlatformGate, QuitGate, LockGate,
// Shell — over the real typed API and the real browser IPC mock (WI-816): the D.5 read
// screens mount in the normal unlocked shell, driven by the native visibility facts along
// the real event path. What these tests prove that the frame's and state layers' tests
// cannot: the subscription is in place before the first window_ready, an unknown window
// starts no reads and invents no fact, the snapshot's pause cancels a pending read once
// while the cache is kept, a tab's close and the lock retire the owner's lifetime and a new
// unlock asks anew, and the visibility facts survive a lock and unlock. Browserproof only:
// no native GUI or restart claim.
import { afterEach, beforeEach, describe, expect, test } from 'bun:test';
import { emit } from '@tauri-apps/api/event';
import { clearMocks } from '@tauri-apps/api/mocks';
import { act, cleanup, render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { App } from '../App';
import { PULSE_CHANGED, WINDOW_VISIBILITY } from '../ipc/generated/events';
import type { WindowVisibility } from '../ipc/generated/WindowVisibility';
import { installMockIpc } from '../ipc/mock';
import { resetOperations } from '../ipc/operations';
import { resetWindowVisibility } from '../state/windowVisibility';
import { settleIpc, until } from '../test/settle';

const calls: { cmd: string; event: string | null }[] = [];
let holdStatus = false;

/** Records every invoke after the mock installed; can hold the status read for a test. */
function interceptInvoke(): void {
  const internals = (
    window as unknown as {
      __TAURI_INTERNALS__: { invoke: (cmd: string, args?: unknown, options?: unknown) => unknown };
    }
  ).__TAURI_INTERNALS__;
  const invoke = internals.invoke;
  internals.invoke = (cmd: string, args?: unknown, options?: unknown) => {
    const event =
      cmd === 'plugin:event|listen'
        ? String((args as { event?: unknown } | undefined)?.event ?? '')
        : null;
    calls.push({ cmd, event });
    if (holdStatus && (cmd === 'cluster_status' || cmd === 'cluster_top')) {
      return new Promise(() => undefined);
    }
    return invoke(cmd, args, options);
  };
}

/**
 * The generated packs name their own fixture target (`fixture-prod`) whatever target the ask
 * named; the real by-name wire always echoes the asked target's name in the report's header.
 * This seam stamps that echo, so the double meets the same contract the WI-971 acceptance
 * polices (a report about another target never speaks for this tab).
 */
function stampStatusTargets(): void {
  const internals = (
    window as unknown as {
      __TAURI_INTERNALS__: { invoke: (cmd: string, args?: unknown, options?: unknown) => unknown };
    }
  ).__TAURI_INTERNALS__;
  const previous = internals.invoke;
  internals.invoke = (cmd, args, options) => {
    const answer = previous(cmd, args, options);
    if (cmd !== 'cluster_status') return answer;
    const target = (args as { target?: unknown } | undefined)?.target;
    if (typeof target !== 'string') return answer;
    return Promise.resolve(answer).then((read) => {
      const arrived = read as {
        reach?: { status?: string };
        report?: { target: { name: string } } | null;
      } | null;
      if (
        arrived !== null &&
        typeof arrived === 'object' &&
        arrived.reach?.status === 'reached' &&
        arrived.report !== null &&
        arrived.report !== undefined
      ) {
        arrived.report.target.name = target;
      }
      return read;
    });
  };
}

const count = (cmd: string) => calls.filter((entry) => entry.cmd === cmd).length;

async function setVisible(visible: boolean, minimized: boolean | null = null): Promise<void> {
  await act(async () => {
    await emit(WINDOW_VISIBILITY, { visible, minimized } satisfies WindowVisibility);
  });
}

beforeEach(() => {
  resetWindowVisibility();
  calls.length = 0;
  holdStatus = false;
  installMockIpc({ opDelayMs: 0 });
  interceptInvoke();
});

afterEach(async () => {
  cleanup();
  await settleIpc();
  // This file's last test leaves visible facts on the module singleton: clean the producer,
  // so no later file inherits an OS report this file invented.
  resetWindowVisibility();
  resetOperations();
  clearMocks();
});

/** The real app, from its lock screen to the unlocked Targets view. */
async function boot() {
  render(<App />);
  await screen.findByRole('heading', { name: 'AppRafter is locked' });
  const user = userEvent.setup();
  await user.click(screen.getByRole('button', { name: 'Unlock' }));
  await screen.findByRole('heading', { level: 1, name: 'Open a cluster' });
  return user;
}

async function openTab(user: ReturnType<typeof userEvent.setup>, name: string) {
  await user.click(screen.getByRole('button', { name: `Open ${name}` }));
  expect(screen.getByRole('tab', { name }).getAttribute('aria-selected')).toBe('true');
  await screen.findByRole('heading', { level: 1, name: 'Overview' });
}

describe('the read screens in the actual App (WI-816)', () => {
  test('the visibility subscription is in place before the first window_ready', async () => {
    let registered: (() => void) | undefined;
    const registration = new Promise<void>((resolve) => {
      registered = resolve;
    });
    const internals = (
      window as unknown as {
        __TAURI_INTERNALS__: { invoke: (cmd: string, args?: unknown) => unknown };
      }
    ).__TAURI_INTERNALS__;
    const invoke = internals.invoke;
    internals.invoke = (cmd, args) => {
      if (
        cmd === 'plugin:event|listen' &&
        (args as { event?: string })?.event === WINDOW_VISIBILITY
      ) {
        return registration.then(() => invoke(cmd, args));
      }
      return invoke(cmd, args);
    };
    render(<App />);
    await screen.findByRole('heading', { name: 'AppRafter is locked' });
    await settleIpc();
    expect(count('window_ready')).toBe(0);
    await act(async () => {
      registered?.();
      await registration;
    });
    await until('reveal follows the actual registration', () => count('window_ready') === 1);
    const listen = calls.findIndex(
      (entry) => entry.cmd === 'plugin:event|listen' && entry.event === 'window-visibility',
    );
    const ready = calls.findIndex((entry) => entry.cmd === 'window_ready');
    expect(listen).toBeGreaterThanOrEqual(0);
    expect(ready).toBeGreaterThanOrEqual(0);
    expect(listen).toBeLessThan(ready);
  });

  test('an unknown window starts no reads; the native snapshot does, and the screens mount', async () => {
    // Hold the mock's window_ready replay: until the native snapshot is delivered, the
    // facts stay unknown — the invariant this test owns (B81) — and the gates answer
    // closed. Releasing it makes the replay the snapshot the first reads ride, exactly as
    // the real reveal publishes at its answer.
    const internals = (
      window as unknown as {
        __TAURI_INTERNALS__: { invoke: (cmd: string, args?: unknown) => unknown };
      }
    ).__TAURI_INTERNALS__;
    const invoke = internals.invoke;
    let release: (() => void) | null = null;
    const released = new Promise<void>((resolve) => {
      release = resolve;
    });
    internals.invoke = (cmd, args) => {
      if (cmd === 'window_ready') return released.then(() => invoke.call(internals, cmd, args));
      return invoke.call(internals, cmd, args);
    };
    const user = await boot();
    await openTab(user, 'prod-eu');
    await settleIpc();
    // The OS has said nothing yet: the gates are closed and no fact is claimed.
    expect(count('cluster_status')).toBe(0);
    expect(count('cluster_top')).toBe(0);
    await act(async () => {
      release?.();
    });
    await until('the first reads ride the window_ready replay', () => count('cluster_status') >= 1);
    await settleIpc();
    expect(count('cluster_top')).toBeGreaterThanOrEqual(1);
    // prod-eu's genuine fixture facts: the Overview's own health verdict.
    expect(await screen.findByRole('heading', { name: 'Health' })).toBeDefined();
    // The Platform screen over the same wire; the sidebar is the generic section navigation.
    await user.click(screen.getByRole('button', { name: 'Platform' }));
    expect(await screen.findByRole('heading', { name: 'Version' })).toBeDefined();
    expect(await screen.findByRole('heading', { name: 'Availability' })).toBeDefined();
  });

  test('a hidden window cancels the pending read once and keeps the cache', async () => {
    const user = await boot();
    await openTab(user, 'prod-eu');
    await setVisible(true);
    await screen.findByRole('heading', { name: 'Health' });
    // A manual refresh whose reads this test holds: pending when the window hides.
    holdStatus = true;
    await user.click(screen.getByRole('button', { name: 'Refresh' }));
    await until('both refresh reads are held', () => count('cluster_status') >= 2);
    await settleIpc();
    expect(count('read_cancel')).toBe(0);
    await setVisible(false);
    await until('the pending reads cancel', () => count('read_cancel') >= 1);
    expect(count('read_cancel')).toBe(2);
    // The cache is kept: the settled facts still show, and nothing claims the window is seen.
    expect(screen.getByRole('heading', { name: 'Health' })).toBeDefined();
    holdStatus = false;
  });

  test('a mounted read view cannot replace the Shell notifier query function', async () => {
    const user = await boot();
    await openTab(user, 'prod-eu');
    await setVisible(true);
    await screen.findByRole('heading', { name: 'Health' });
    await settleIpc();
    const before = count('notifier_info');
    await act(async () => {
      await emit(PULSE_CHANGED, null);
    });
    await until(
      'the Shell still fetches the real notifier_info',
      () => count('notifier_info') > before,
    );
  });

  test('a tab close retires the owner; a reopen asks anew; the lock clears; a new unlock asks again', async () => {
    const user = await boot();
    await openTab(user, 'prod-eu');
    await setVisible(true);
    await screen.findByRole('heading', { name: 'Health' });
    // The Nodes screen's one inspection ask over the real operation lifecycle; the sidebar
    // is the generic section navigation (WI-973: the read frame renders no picker).
    await user.click(screen.getByRole('button', { name: 'Nodes' }));
    await until('the first node ask', () => count('op_start_node_status') === 1);
    await screen.findByRole('heading', { name: 'Machine' });
    // Section cycles and a hide keep the one ask (the hidden tab's Activity retains it).
    await user.click(screen.getByRole('button', { name: 'Overview' }));
    await user.click(screen.getByRole('button', { name: 'Nodes' }));
    expect(count('op_start_node_status')).toBe(1);
    // Leaving the read sections must retain both inspection and the controlled Live state.
    await user.click(screen.getByRole('switch', { name: 'Live' }));
    await user.click(screen.getByRole('button', { name: 'Target' }));
    await screen.findByRole('heading', { level: 1, name: 'Target' });
    await user.click(screen.getByRole('button', { name: 'Nodes' }));
    await screen.findByRole('heading', { name: 'Machine' });
    expect(screen.getByRole('switch', { name: 'Paused' })).toBeDefined();
    expect(count('op_start_node_status')).toBe(1);
    // Close retires the tab's scope once; the Targets view shows.
    await user.click(screen.getByRole('button', { name: 'Close prod-eu' }));
    await screen.findByRole('heading', { level: 1, name: 'Open a cluster' });
    expect(count('op_start_node_status')).toBe(1);
    // A reopen is a new owner: its first shown Nodes asks anew.
    await openTab(user, 'prod-eu');
    await user.click(screen.getByRole('button', { name: 'Nodes' }));
    await until('the second node ask', () => count('op_start_node_status') === 2);
    // The lock ends the session; the next unlock is a new session whose owner asks again.
    await user.click(screen.getByRole('button', { name: /^Lock/ }));
    await screen.findByRole('heading', { name: 'AppRafter is locked' });
    await user.click(screen.getByRole('button', { name: 'Unlock' }));
    await screen.findByRole('heading', { level: 1, name: 'Open a cluster' });
    await openTab(user, 'prod-eu');
    await user.click(screen.getByRole('button', { name: 'Nodes' }));
    await until('the third node ask', () => count('op_start_node_status') === 3);
  });

  test('the visibility facts survive a lock and unlock: a hidden window still pauses', async () => {
    const user = await boot();
    await setVisible(false);
    await openTab(user, 'prod-eu');
    await settleIpc();
    expect(count('cluster_status')).toBe(0);
    // Lock and unlock: the shell is rebuilt, the facts are not.
    await user.click(screen.getByRole('button', { name: /^Lock/ }));
    await screen.findByRole('heading', { name: 'AppRafter is locked' });
    await user.click(screen.getByRole('button', { name: 'Unlock' }));
    await screen.findByRole('heading', { level: 1, name: 'Open a cluster' });
    await openTab(user, 'prod-eu');
    await settleIpc();
    expect(count('cluster_status')).toBe(0);
    // The snapshot says visible: the reads start.
    await setVisible(true);
    await until('the reads after the unlock', () => count('cluster_status') >= 1);
  });

  test('WI-971: the shown tab says the Overview’s known zero, not the pulse’s unknown', async () => {
    stampStatusTargets();
    const user = await boot();
    await setVisible(true);
    await openTab(user, 'prod-eu');
    // The page's own read answers the real fixture: reached, zero plans, health OK. The
    // notifier's pulse for this target cannot count (its approvals are unknown) — the owner's
    // reported split: the page said zero while the tab's badge said '?'.
    await screen.findByText('No plans are waiting for a decision');
    await until('the sourced tab replaces the unknown badge', () => {
      const tab = screen.getByRole('tab', { name: 'prod-eu' });
      return (
        tab.querySelector('.badge') === null &&
        tab.querySelector('.dot')?.getAttribute('aria-label') ===
          'Healthy · from the current Overview read'
      );
    });
    expect(
      screen.getByRole('tab', {
        name: 'prod-eu',
        description: 'Healthy · no approvals waiting · from the current Overview read',
      }),
    ).toBeDefined();
    // One fact, one source: the tab sentence names the Overview read it mirrors.
    expect(screen.getByText('No plans are waiting for a decision')).toBeDefined();
  });

  test('WI-971: a failed refresh retires the sourced zero — the pulse words stand again', async () => {
    stampStatusTargets();
    const internals = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (cmd: string, args?: unknown, options?: unknown) => unknown;
        };
      }
    ).__TAURI_INTERNALS__;
    const previous = internals.invoke;
    let failStatus = false;
    internals.invoke = (cmd, args, options) => {
      if (failStatus && cmd === 'cluster_status') {
        return Promise.reject({
          code: 'apprafter::core::store_refused',
          message: 'the store refused this ask',
          help: null,
          causes: [],
          fields: {},
        });
      }
      return previous(cmd, args, options);
    };
    const user = await boot();
    await setVisible(true);
    await openTab(user, 'prod-eu');
    await screen.findByText('No plans are waiting for a decision');
    await until('the sourced known zero stands', () => {
      const tab = screen.getByRole('tab', { name: 'prod-eu' });
      return (
        tab.querySelector('.badge') === null &&
        tab.querySelector('.dot')?.getAttribute('aria-label') ===
          'Healthy · from the current Overview read'
      );
    });
    // The backend then refuses: the entry keeps its old success data while its state turns
    // error. The tab must drop the sourced zero — a retained answer is not a current one.
    failStatus = true;
    await user.click(screen.getByRole('button', { name: 'Refresh' }));
    await until('the refused read retires the sourced facts', () => {
      const tab = screen.getByRole('tab', { name: 'prod-eu' });
      return (
        tab.querySelector('.badge')?.getAttribute('title') === 'Approval count unavailable' &&
        tab.querySelector('.dot')?.getAttribute('aria-label') === 'Health unavailable'
      );
    });
    // No split the other way either: the page no longer shows the old zero as current.
    expect(screen.queryByText('No plans are waiting for a decision')).toBeNull();
  });

  test('WI-971: a paused read ages out of the sourced facts at the saved cadence', async () => {
    stampStatusTargets();
    const user = await boot();
    await setVisible(true);
    await openTab(user, 'prod-eu');
    await screen.findByText('No plans are waiting for a decision');
    await until('the sourced known zero stands', () => {
      const tab = screen.getByRole('tab', { name: 'prod-eu' });
      return (
        tab.querySelector('.badge') === null &&
        tab.querySelector('.dot')?.getAttribute('aria-label') ===
          'Healthy · from the current Overview read'
      );
    });
    // The window hides: the saved minimized pause stops the polls, and nothing refreshes
    // the receipt. The sourced facts stand only while the receipt is within the cadence.
    await setVisible(false);
    await new Promise((resolve) => setTimeout(resolve, 6_500));
    expect(
      screen.getByRole('tab', { name: 'prod-eu' }).querySelector('.badge')?.getAttribute('title'),
    ).toBe('Approval count unavailable');
    expect(
      screen
        .getByRole('tab', { name: 'prod-eu' })
        .querySelector('.dot')
        ?.getAttribute('aria-label'),
    ).toBe('Health unavailable');
  }, 20_000);
});
