// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The tray owner and the first-close notice in the actual App (WI-952): the real composition —
// RevealWindow, WindowVisibilityHost, ThemeController, PlatformGate, QuitGate, TrayHost,
// LockGate, Shell — over the real typed API and the real browser IPC mock, driven along the
// real event wire (`tray-changed`, `quitting`) by the mock tray harness. What frame and state
// tests cannot prove: exactly one net tray listener and one read owner across locks, a
// StrictMode replay and a remount; the notice visible while locked with the lock's own copy;
// a failed reply keeping the notice with retry; Cancel callable while Continue waits and its
// answer superseding the first; a superseded native request retiring the reply minted for the
// old one; a hint landing during a held initial read; the actual Settings rows following the
// one shared read without writes on capability changes; answering the notice spending no idle
// time through the actual LockGate; and QuitGate winning, retiring the owner, its listener and
// a late held answer. Browserproof only: no native tray or hide is claimed by any of it.
import { afterEach, beforeEach, describe, expect, test } from 'bun:test';
import { emit } from '@tauri-apps/api/event';
import { clearMocks } from '@tauri-apps/api/mocks';
import { act, cleanup, render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { StrictMode } from 'react';
import { App } from '../App';
import { QUITTING, TRAY_CHANGED } from '../ipc/generated/events';
import type { Quitting } from '../ipc/generated/Quitting';
import { installMockIpc, mockTray } from '../ipc/mock';
import { resetOperations } from '../ipc/operations';
import { resetWindowVisibility } from '../state/windowVisibility';
import { settleIpc, until } from '../test/settle';

const TITLE = 'Keep AppRafter running in the tray';
const KEEP_RUNNING = 'Keep running';
const CANCEL = 'Cancel';
const REFUSAL = 'the close notice flow is not active; the request was left unchanged';
const LOCKED_COPY =
  'AppRafter is locked right now and stays locked in the tray: closing the window neither locks nor unlocks the app.';
const FILES_CHECK = 'Checking continues while the app is locked.';
const UNKNOWN_SUB = 'Whether this desktop can show a tray icon has not been checked.';

const calls: { cmd: string; event: string | null }[] = [];
/** Hold exactly the next tray_info, so a read is genuinely in flight when a hint lands. */
let holdNextTrayInfo = false;
/** The resolver of the held tray_info, for fixtures that release it deterministically. */
let releaseHeldTrayInfo = (): void => {};

function interceptInvoke(): void {
  const internals = (
    window as unknown as {
      __TAURI_INTERNALS__: { invoke: (cmd: string, args?: unknown, options?: unknown) => unknown };
    }
  ).__TAURI_INTERNALS__;
  const invoke = internals.invoke;
  internals.invoke = (cmd: string, args?: unknown, options?: unknown) => {
    const event =
      cmd === 'plugin:event|listen' || cmd === 'plugin:event|unlisten'
        ? String((args as { event?: unknown } | undefined)?.event ?? '')
        : null;
    calls.push({ cmd, event });
    if (cmd === 'tray_info' && holdNextTrayInfo) {
      holdNextTrayInfo = false;
      const answer = invoke(cmd, args, options) as Promise<unknown>;
      return new Promise((resolve, reject) => {
        releaseHeldTrayInfo = () => answer.then(resolve, reject);
      });
    }
    return invoke(cmd, args, options);
  };
}

const count = (cmd: string) => calls.filter((entry) => entry.cmd === cmd).length;
const eventCalls = (cmd: 'plugin:event|listen' | 'plugin:event|unlisten', name: string) =>
  calls.filter((entry) => entry.cmd === cmd && entry.event === name).length;
/** Net tray listeners: what was registered minus what was disposed. */
const trayListeners = () =>
  eventCalls('plugin:event|listen', 'tray-changed') -
  eventCalls('plugin:event|unlisten', 'tray-changed');

beforeEach(() => {
  resetWindowVisibility();
  calls.length = 0;
  holdNextTrayInfo = false;
  releaseHeldTrayInfo = (): void => {};
  installMockIpc({ opDelayMs: 0 });
  interceptInvoke();
});

afterEach(async () => {
  cleanup();
  await settleIpc();
  resetWindowVisibility();
  resetOperations();
  clearMocks();
});

/** The real app, from its lock screen to the unlocked Targets view. */
async function boot(): Promise<ReturnType<typeof userEvent.setup>> {
  render(<App />);
  await screen.findByRole('heading', { name: 'AppRafter is locked' });
  const user = userEvent.setup();
  await user.click(screen.getByRole('button', { name: 'Unlock' }));
  await screen.findByRole('heading', { level: 1, name: 'Open a cluster' });
  await act(settleIpc);
  return user;
}

/** The real app stopped on its lock screen. */
async function bootLocked(): Promise<ReturnType<typeof userEvent.setup>> {
  render(<App />);
  await screen.findByRole('heading', { name: 'AppRafter is locked' });
  await act(settleIpc);
  return userEvent.setup();
}

const dialog = () => screen.getByRole('dialog', { name: TITLE });
const noticeGone = () => screen.queryByRole('dialog', { name: TITLE }) === null;
const button = (name: string) => screen.getByRole('button', { name });

/** The native shell mints a request and announces it on the real event wire. */
const mint = (requestId: number) =>
  mockTray().set({ capability: { status: 'available' }, closeNotice: { requestId } });

const capability = (capability: Parameters<ReturnType<typeof mockTray>['set']>[0]['capability']) =>
  mockTray().set({ capability, closeNotice: null });

describe('the tray owner and first-close notice in the actual App (WI-952)', () => {
  test('one net tray listener and one read across lock and unlock; the kept entry is not re-read', async () => {
    await boot();
    expect(trayListeners()).toBe(1);
    expect(count('tray_info')).toBe(1);
    const user = userEvent.setup();
    await user.click(screen.getByRole('button', { name: /^Lock/ }));
    await screen.findByRole('heading', { name: 'AppRafter is locked' });
    expect(trayListeners()).toBe(1);
    expect(count('tray_info')).toBe(1);
    await user.click(screen.getByRole('button', { name: 'Unlock' }));
    await screen.findByRole('heading', { level: 1, name: 'Open a cluster' });
    await act(settleIpc);
    expect(trayListeners()).toBe(1);
    expect(count('tray_info')).toBe(1);
  });

  test('a StrictMode replay leaves one net listener and one owner; the replayed read is discarded', async () => {
    render(
      <StrictMode>
        <App />
      </StrictMode>,
    );
    await screen.findByRole('heading', { name: 'AppRafter is locked' });
    const user = userEvent.setup();
    await user.click(screen.getByRole('button', { name: 'Unlock' }));
    await screen.findByRole('heading', { level: 1, name: 'Open a cluster' });
    await act(settleIpc);
    // The replayed attempt was disposed (one unlisten); the survivor is the one listener.
    expect(trayListeners()).toBe(1);
    expect(eventCalls('plugin:event|listen', 'tray-changed')).toBe(2);
    expect(eventCalls('plugin:event|unlisten', 'tray-changed')).toBe(1);
    // The replay's read was cancelled while it waited for the registration; its invoke still
    // goes out (the read does not abort the wire) and its answer is discarded — the surviving
    // registration's read is the one applied. Two invokes, one applied answer, one owner.
    expect(count('tray_info')).toBe(2);
    // And the surviving owner serves the notice: a request shows and answers exactly once.
    mockTray().behave('ok');
    await mint(41);
    await screen.findByRole('dialog', { name: TITLE });
    await user.click(button(KEEP_RUNNING));
    await until('the answered notice is gone', noticeGone);
    expect(mockTray().trace()).toEqual([{ requestId: 41, choice: 'continue' }]);
    // The hint of the mint read again (the third read, applied): still this one owner.
    expect(trayListeners()).toBe(1);
  });

  test('a remount replaces the owner: net one listener again, and the new owner reads again', async () => {
    const user = await boot();
    expect(trayListeners()).toBe(1);
    expect(count('tray_info')).toBe(1);
    cleanup();
    await act(settleIpc);
    // The mock stays unlocked across the remount: the new app opens straight on the shell.
    render(<App />);
    await screen.findByRole('heading', { level: 1, name: 'Open a cluster' });
    await act(settleIpc);
    expect(trayListeners()).toBe(1);
    expect(count('tray_info')).toBe(2);
    // The replaced owner still serves the notice: a request shows and answers once.
    mockTray().behave('ok');
    await mint(23);
    await screen.findByRole('dialog', { name: TITLE });
    await user.click(button(KEEP_RUNNING));
    await until('the answered notice is gone', noticeGone);
    expect(mockTray().trace()).toEqual([{ requestId: 23, choice: 'continue' }]);
  });

  test('locked: the notice shows over the lock screen with the lock copy; Continue answers and dismisses; no settings write', async () => {
    const user = await bootLocked();
    await mint(11);
    await screen.findByRole('dialog', { name: TITLE });
    expect(screen.getByText(LOCKED_COPY)).toBeDefined();
    expect(screen.getByText(FILES_CHECK)).toBeDefined();
    // A locked app names no idle timer at all.
    expect(screen.queryByText(/min without use/)).toBeNull();
    mockTray().behave('ok');
    await user.click(button(KEEP_RUNNING));
    await until('the acknowledged notice is gone', noticeGone);
    expect(mockTray().trace()).toEqual([{ requestId: 11, choice: 'continue' }]);
    expect(count('settings_set')).toBe(0);
    // The lock owns the screen state; answering a notice changed nothing about it.
    expect(screen.getByRole('heading', { name: 'AppRafter is locked' })).toBeDefined();
  });

  test('unlocked: the copy names the saved idle period; Cancel takes the close back', async () => {
    const user = await boot();
    await mint(12);
    await screen.findByRole('dialog', { name: TITLE });
    // The mock's saved auto-lock is 10: the dynamic minutes, named as an idle period.
    expect(screen.getByText(/after 10 min without use the app locks itself/)).toBeDefined();
    expect(screen.getByText(FILES_CHECK)).toBeDefined();
    mockTray().behave('ok');
    await user.click(button(CANCEL));
    await until('the taken-back notice is gone', noticeGone);
    expect(mockTray().trace()).toEqual([{ requestId: 12, choice: 'cancel' }]);
    expect(count('settings_set')).toBe(0);
  });

  test('a failed reply keeps the same notice with the refusal and a working retry', async () => {
    const user = await boot();
    await mint(13);
    await screen.findByRole('dialog', { name: TITLE });
    // A fresh install has no flow: the reply refuses with Rust's codeless safe words.
    await user.click(button(KEEP_RUNNING));
    await screen.findByRole('alert');
    expect(screen.getByRole('alert').textContent).toContain(REFUSAL);
    expect(dialog()).toBeDefined();
    // Both controls stayed reachable through the failure; Cancel would dismiss as usual.
    expect(button(KEEP_RUNNING).getAttribute('aria-disabled')).toBeNull();
    expect((button(CANCEL) as HTMLButtonElement).disabled).toBe(false);
    // The retry against an acknowledging native completes the request.
    mockTray().behave('ok');
    await user.click(button(KEEP_RUNNING));
    await until('the retried notice is gone', noticeGone);
    expect(mockTray().trace()).toEqual([
      { requestId: 13, choice: 'continue' },
      { requestId: 13, choice: 'continue' },
    ]);
  });

  test('Continue waits, stays single-submit, and Cancel remains callable while it waits', async () => {
    const user = await boot();
    await mint(14);
    await screen.findByRole('dialog', { name: TITLE });
    mockTray().behave('hold');
    await user.click(button(KEEP_RUNNING));
    expect(button(KEEP_RUNNING).getAttribute('aria-disabled')).toBe('true');
    // A second Continue does not go out.
    await user.click(button(KEEP_RUNNING));
    expect(mockTray().trace()).toEqual([{ requestId: 14, choice: 'continue' }]);
    // The close can still be taken back while the first answer waits.
    expect((button(CANCEL) as HTMLButtonElement).disabled).toBe(false);
    await user.click(button(CANCEL));
    expect(mockTray().trace()).toEqual([
      { requestId: 14, choice: 'continue' },
      { requestId: 14, choice: 'cancel' },
    ]);
    // The acknowledge lands first and dismisses; the stale cancel touches nothing.
    mockTray().answerHeld('ok');
    await act(settleIpc);
    await until('the notice is gone after the acknowledged answer', noticeGone);
    expect(mockTray().trace()).toHaveLength(2);
  });

  test('a superseded request retires the reply minted for the old one and presents the new one fresh', async () => {
    const user = await boot();
    mockTray().behave('hold');
    await mint(31);
    await screen.findByRole('dialog', { name: TITLE });
    await user.click(button(KEEP_RUNNING));
    expect(button(KEEP_RUNNING).getAttribute('aria-disabled')).toBe('true');
    // The native replaced the request: the notice presents the new id, fresh — the pending
    // state of the retired reply leaves with it.
    await mint(32);
    await until(
      'the new request is presented fresh',
      () => button(KEEP_RUNNING).getAttribute('aria-disabled') === null,
    );
    expect(screen.queryByRole('alert')).toBeNull();
    expect(button(KEEP_RUNNING).getAttribute('aria-disabled')).toBeNull();
    // The old reply settles after the supersession: it touches nothing.
    mockTray().answerHeld('ok');
    await act(settleIpc);
    expect(dialog()).toBeDefined();
    expect(screen.queryByRole('alert')).toBeNull();
    expect(mockTray().trace()).toEqual([{ requestId: 31, choice: 'continue' }]);
    // The new request answers as its own: a cancel names 32, and the notice goes.
    mockTray().behave('ok');
    await user.click(button(CANCEL));
    await until('the superseded request is gone', noticeGone);
    expect(mockTray().trace()).toEqual([
      { requestId: 31, choice: 'continue' },
      { requestId: 32, choice: 'cancel' },
    ]);
  });

  test('a burst of hints reads once: coalesced, the last answer wins', async () => {
    await boot();
    expect(count('tray_info')).toBe(1);
    await act(async () => {
      await emit(TRAY_CHANGED, null);
      await emit(TRAY_CHANGED, null);
      await emit(TRAY_CHANGED, null);
    });
    await act(settleIpc);
    // Three hints in one breath are one coalesced reread, which answers what stands now.
    expect(count('tray_info')).toBe(2);
  });

  test('a hint during a held initial read ends in the current snapshot, not the stale one', async () => {
    holdNextTrayInfo = true;
    const user = await boot();
    expect(count('tray_info')).toBe(1);
    await act(settleIpc);
    // The initial read is still in flight when the native mints a request.
    await mint(5);
    await screen.findByRole('dialog', { name: TITLE });
    expect(count('tray_info')).toBe(2);
    // What the notice presents is the current request: a cancel names 5, nothing else.
    mockTray().behave('ok');
    await user.click(button(CANCEL));
    await until('the raced notice is gone', noticeGone);
    expect(mockTray().trace()).toEqual([{ requestId: 5, choice: 'cancel' }]);
  });

  test('the actual Settings rows follow the one shared read and never write on a capability change', async () => {
    const user = await boot();
    await user.click(screen.getByRole('button', { name: /Settings/ }));
    await screen.findByRole('dialog', { name: 'Settings' });
    const badge = () => screen.getByRole('switch', { name: 'Count in the tray icon' });
    const close = () => screen.getByRole('switch', { name: 'Close to tray' });
    // The mock's truthful Unknown until a native shell is measured: saved booleans, no guesses.
    expect((badge() as HTMLButtonElement).disabled).toBe(true);
    expect((close() as HTMLButtonElement).disabled).toBe(true);
    expect(badge().getAttribute('aria-checked')).toBe('true');
    expect(close().getAttribute('aria-checked')).toBe('true');
    expect(screen.getAllByText(UNKNOWN_SUB)).toHaveLength(2);
    expect(count('settings_set')).toBe(0);
    // The capability arrives on the real wire: the rows open, still without any write.
    await capability({ status: 'available' });
    await until(
      'the rows opened with the capability',
      () => (badge() as HTMLButtonElement).disabled === false,
    );
    expect((close() as HTMLButtonElement).disabled).toBe(false);
    expect(count('settings_set')).toBe(0);
    expect(count('tray_info')).toBe(2);
    // One save of one choice: the whole settings object with trayBadge changed.
    await user.click(badge());
    await until('the badge choice was saved', () => count('settings_set') === 1);
    expect(badge().getAttribute('aria-checked')).toBe('false');
    // The capability is lost again: the rows dim, the saved booleans stay, no write happens.
    await capability({ status: 'unknown', reason: 'The tray is not measurable right now.' });
    await until('the rows dimmed again', () => (badge() as HTMLButtonElement).disabled === true);
    expect(badge().getAttribute('aria-checked')).toBe('false');
    expect(close().getAttribute('aria-checked')).toBe('true');
    expect(screen.getAllByText('The tray is not measurable right now.')).toHaveLength(2);
    expect(count('settings_set')).toBe(1);
  });

  test('answering the notice spends no idle time; ordinary use right after does', async () => {
    const user = await boot();
    await act(settleIpc);
    expect(count('activity')).toBe(0);
    await mint(15);
    await screen.findByRole('dialog', { name: TITLE });
    // In the notice's whole modal layer: the panel, and the Escape that takes the close back.
    await user.click(dialog());
    expect(count('activity')).toBe(0);
    expect(dialog()).toBeDefined();
    // The Esc is an answer: the acknowledging native takes the request back.
    mockTray().behave('ok');
    await user.keyboard('{Escape}');
    await until('the notice is gone after Esc', noticeGone);
    expect(count('activity')).toBe(0);
    // Ordinary use outside the notice counts again at once.
    await user.click(screen.getByRole('heading', { level: 1, name: 'Open a cluster' }));
    await until('the first ordinary ping', () => count('activity') === 1);
  });

  test('QuitGate wins: the owner retires with the quit and a late held answer touches nothing', async () => {
    const user = await boot();
    mockTray().behave('hold');
    await mint(16);
    await screen.findByRole('dialog', { name: TITLE });
    await user.click(button(KEEP_RUNNING));
    expect(button(KEEP_RUNNING).getAttribute('aria-disabled')).toBe('true');
    await act(async () => {
      await emit(QUITTING, { running: 1, waitMs: 15_000 } satisfies Quitting);
    });
    expect(await screen.findByText('Stopping 1 operation…')).toBeDefined();
    expect(noticeGone()).toBe(true);
    // The quit unmounted the owner: its listener went with it.
    expect(trayListeners()).toBe(0);
    // The held answer settles after the teardown: nothing reopens, nothing resubmits.
    mockTray().answerHeld('ok');
    await act(settleIpc);
    expect(screen.getByText('Stopping 1 operation…')).toBeDefined();
    expect(noticeGone()).toBe(true);
    expect(mockTray().trace()).toEqual([{ requestId: 16, choice: 'continue' }]);
  });
});
describe('the readiness handshake of the mounted owner in the actual App (WI-953)', () => {
  test('the host announces readiness only after its own listener, an actually usable read and settled-success copy facts', async () => {
    await boot();
    await until('the readiness episode announced itself', () =>
      mockTray()
        .readinessTrace()
        .some((entry) => entry.event === 'ready'),
    );
    // Exactly one episode: one prepare, one ready, same id, nothing else.
    expect(mockTray().readinessTrace()).toEqual([
      { id: 1, event: 'prepare' },
      { id: 1, event: 'ready' },
    ]);
  });

  test('a held first read announces nothing: zero readiness calls before the read resolves', async () => {
    holdNextTrayInfo = true;
    await boot();
    // The first tray read is genuinely in flight and unusable: the episode has not even
    // prepared, let alone readied — zero readiness calls before it resolves.
    expect(count('tray_info')).toBe(1);
    await act(settleIpc);
    expect(mockTray().readinessTrace()).toEqual([]);
    // The read resolves: the whole truth is in hand and the episode announces.
    releaseHeldTrayInfo();
    await until('the readiness episode announced itself after the read resolved', () =>
      mockTray()
        .readinessTrace()
        .some((entry) => entry.event === 'ready'),
    );
    expect(mockTray().readinessTrace()).toEqual([
      { id: 1, event: 'prepare' },
      { id: 1, event: 'ready' },
    ]);
  });

  test('a refused listener never readies — and the WI-952 read still settles truthfully', async () => {
    const internals = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (cmd: string, args?: unknown, options?: unknown) => unknown;
        };
      }
    ).__TAURI_INTERNALS__;
    const invoke = internals.invoke;
    internals.invoke = (cmd: string, args?: unknown, options?: unknown) => {
      if (
        cmd === 'plugin:event|listen' &&
        String((args as { event?: unknown } | undefined)?.event ?? '') === 'tray-changed'
      ) {
        return Promise.reject(new Error('the event wire refused the tray listener'));
      }
      return invoke(cmd, args, options);
    };
    await boot();
    // The read was released exactly as WI-952 releases it (the cache answers), but the
    // listener never landed: eligibility never held, so not even a prepare ran.
    expect(count('tray_info')).toBeGreaterThanOrEqual(1);
    await act(settleIpc);
    expect(mockTray().readinessTrace()).toEqual([]);
  });

  test('a settled read failure revokes the episode, and recovery is a successful fresh read with a new registration', async () => {
    await boot();
    await until('the readiness episode announced itself', () =>
      mockTray()
        .readinessTrace()
        .some((entry) => entry.event === 'ready'),
    );
    // One settled tray-read failure: the episode is revoked — retained data or not,
    // correction 5 bars readiness across a settled failure.
    mockTray().behave('ok');
    await mint(31);
    await screen.findByRole('dialog', { name: TITLE });
    let failTrayRead = true;
    const internals = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (cmd: string, args?: unknown, options?: unknown) => unknown;
        };
      }
    ).__TAURI_INTERNALS__;
    const invoke = internals.invoke;
    internals.invoke = (cmd: string, args?: unknown, options?: unknown) => {
      if (cmd === 'tray_info' && failTrayRead) {
        return Promise.reject(new Error('the tray read failed this once'));
      }
      return invoke(cmd, args, options);
    };
    await mint(31);
    await until('the settled failure revoked the episode', () =>
      mockTray()
        .readinessTrace()
        .some((entry) => entry.id === 1 && entry.event === 'revoke'),
    );
    // Recovery on the next real eligibility edge — a successful fresh read: a new
    // registration announces itself. Never a retry of the revoked id.
    failTrayRead = false;
    await mint(31);
    await until('the fresh registration readied', () =>
      mockTray()
        .readinessTrace()
        .some((entry) => entry.id === 2 && entry.event === 'ready'),
    );
    const trace = mockTray().readinessTrace();
    expect(trace).toEqual([
      { id: 1, event: 'prepare' },
      { id: 1, event: 'ready' },
      { id: 1, event: 'revoke' },
      { id: 2, event: 'prepare' },
      { id: 2, event: 'ready' },
    ]);
    // The notice answered exactly once through the whole recovery.
    await userEvent.setup().click(button(KEEP_RUNNING));
    await until('the notice answered and gone', noticeGone);
    expect(mockTray().trace()).toEqual([{ requestId: 31, choice: 'continue' }]);
  });

  test('a refused ready stays retired with no ability edge — no immediate retry loop, no third prepare', async () => {
    mockTray().failReadiness('ready', {
      code: null,
      message: 'the readiness announcement was not accepted',
      help: null,
      causes: [],
      fields: {},
    });
    await boot();
    await until('the refused episode disposed its own id', () =>
      mockTray()
        .readinessTrace()
        .some((entry) => entry.event === 'revoke'),
    );
    const trace = mockTray().readinessTrace();
    expect(trace).toEqual([
      { id: 1, event: 'prepare' },
      { id: 1, event: 'revoke' },
    ]);
    // Ability is unchanged, so nothing re-prepares: one episode per real
    // eligibility transition, never an unbounded retry loop.
    await act(settleIpc);
    await act(settleIpc);
    expect(mockTray().readinessTrace()).toEqual(trace);
    expect(count('tray_notice_prepare')).toBe(1);
    // Ordinary use of the app (a capability hint) is not an eligibility edge either.
    await capability({ status: 'available' });
    await act(settleIpc);
    expect(mockTray().readinessTrace()).toEqual(trace);
    expect(count('tray_notice_prepare')).toBe(1);
  });

  test('controlled interleaving: a stale rejected ready can neither clear, ready nor quit the established successor', async () => {
    // Controlled promises: hold every ready, release them in an order that
    // interleaves a stale rejection past a newer episode's establishment.
    const held: { id: number; reject: () => void; resolve: () => void }[] = [];
    let quits = 0;
    const failTrayRead = { failed: false };
    const readyHoldingInvoke =
      (failTrayReadSource: { failed: boolean }) =>
      (cmd: string, args?: unknown, options?: unknown): unknown => {
        if (cmd === 'tray_info' && failTrayReadSource.failed) {
          return Promise.reject(new Error('the tray read failed this once'));
        }
        if (cmd === 'tray_notice_ready') {
          const registration = Number((args as { registration?: unknown }).registration);
          return new Promise((resolve, reject) => {
            held.push({
              id: registration,
              resolve: () => resolve(null),
              reject: () =>
                reject({
                  code: null,
                  message: 'the readiness announcement was not accepted',
                  help: null,
                  causes: [],
                  fields: {},
                }),
            });
          });
        }
        if (cmd === 'quit') {
          quits += 1;
          return Promise.reject(new Error('quit must not be asked'));
        }
        return invoke(cmd, args, options);
      };
    const internals = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (cmd: string, args?: unknown, options?: unknown) => unknown;
        };
      }
    ).__TAURI_INTERNALS__;
    const invoke = internals.invoke;
    internals.invoke = (cmd, args, options) => readyHoldingInvoke(failTrayRead)(cmd, args, options);
    await boot();
    await until('the first ready is held', () => held.length === 1);
    // Real eligibility edge one: a settled read failure disposes episode one — its
    // revoke lands (the held ready for id 1 is still parked).
    failTrayRead.failed = true;
    mockTray().behave('ok');
    await mint(41);
    await until('episode one revoked', () =>
      mockTray()
        .readinessTrace()
        .some((entry) => entry.id === 1 && entry.event === 'revoke'),
    );
    // Real eligibility edge two: a successful fresh read — episode two prepares.
    failTrayRead.failed = false;
    await mint(41);
    await until('episode two prepared', () =>
      mockTray()
        .readinessTrace()
        .some((entry) => entry.id === 2 && entry.event === 'prepare'),
    );
    // The successor's ready is released FIRST and resolves (the interception
    // holds it, so the trace carries no ready entry for it): episode two is
    // established.
    const second = held.find((entry) => entry.id === 2);
    if (!second) throw new Error('the successor ready invocation was never held');
    second.resolve();
    await act(settleIpc);
    const traceBefore = mockTray().readinessTrace();
    // NOW the stale rejected ready for episode one lands: it must change
    // nothing — no revoke, no ready, and no quit ask (quit is counted by the
    // interception).
    const stale = held.find((entry) => entry.id === 1);
    if (!stale) throw new Error('the stale ready invocation was never held');
    stale.reject();
    await act(settleIpc);
    expect(mockTray().readinessTrace()).toEqual(traceBefore);
    expect(quits).toBe(0);
    // The successor is proven LIVE and current: the next real ability edge
    // disposes exactly ITS registration.
    failTrayRead.failed = true;
    await mint(41);
    await until('episode two revoked', () =>
      mockTray()
        .readinessTrace()
        .some((entry) => entry.id === 2 && entry.event === 'revoke'),
    );
    expect(quits).toBe(0);
    // And the page still presents and answers exactly once, from a fresh
    // successful read.
    failTrayRead.failed = false;
    await mint(41);
    await screen.findByRole('dialog', { name: TITLE });
    await userEvent.setup().click(button(KEEP_RUNNING));
    await until('the notice answered and gone', noticeGone);
    expect(mockTray().trace()).toEqual([{ requestId: 41, choice: 'continue' }]);
  });

  test('a revoke that itself rejects cannot prove retirement: the existing normal quit is asked once', async () => {
    await boot();
    await until('the readiness episode announced itself', () =>
      mockTray()
        .readinessTrace()
        .some((entry) => entry.event === 'ready'),
    );
    // From here, every revoke is refused by the transport and quit is counted.
    let quits = 0;
    const internals = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (cmd: string, args?: unknown, options?: unknown) => unknown;
        };
      }
    ).__TAURI_INTERNALS__;
    const invoke = internals.invoke;
    internals.invoke = (cmd: string, args?: unknown, options?: unknown) => {
      if (cmd === 'tray_notice_revoke') return Promise.reject(new Error('the bridge is gone'));
      if (cmd === 'quit') quits += 1;
      return invoke(cmd, args, options);
    };
    // The teardown's revoke is the failed retirement episode.
    cleanup();
    await act(settleIpc);
    expect(quits).toBe(1);
  });

  test('ordinary lock and unlock keep the episode; a native page retirement fences without page-side action', async () => {
    const user = await boot();
    await until('the readiness episode announced itself', () =>
      mockTray()
        .readinessTrace()
        .some((entry) => entry.event === 'ready'),
    );
    expect(mockTray().readinessTrace()).toEqual([
      { id: 1, event: 'prepare' },
      { id: 1, event: 'ready' },
    ]);
    await user.click(screen.getByRole('button', { name: /^Lock/ }));
    await screen.findByRole('heading', { name: 'AppRafter is locked' });
    await user.click(screen.getByRole('button', { name: 'Unlock' }));
    await screen.findByRole('heading', { level: 1, name: 'Open a cluster' });
    await act(settleIpc);
    // Plain lock/unlock keeps the entry settled-successful: the episode is retained.
    expect(mockTray().readinessTrace()).toEqual([
      { id: 1, event: 'prepare' },
      { id: 1, event: 'ready' },
    ]);
    // The native MAIN page retirement fences the generation without any page-side
    // knowledge: the notice flow still presents from the cache and answers once.
    await mockTray().retirePage();
    expect(mockTray().readinessTrace().at(-1)).toEqual({ id: 1, event: 'retire' });
    mockTray().behave('ok');
    await mint(23);
    await screen.findByRole('dialog', { name: TITLE });
    await user.click(button(KEEP_RUNNING));
    await until('the notice answered and gone', noticeGone);
    expect(mockTray().trace()).toEqual([{ requestId: 23, choice: 'continue' }]);
  });
});
