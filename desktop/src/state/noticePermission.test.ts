// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The gate-owned session behind WI-995's first-unlock ask: hook tests on an isolated instance
// (renderHook), no DOM, no port, no shared module — the rules the mounted tests then only watch
// from outside (one unlock trigger per session, a lock or the switch going off suppresses
// without re-arming, a request's answer can reopen nothing).

import { afterEach, describe, expect, mock, test } from 'bun:test';
import { act, renderHook } from '@testing-library/react';
import type { NoticePermissionRequestOutcome, NoticePermissionState } from './noticePermission';
import { useNoticePermissionSession, useWindowsNoticePermissionStatus } from './noticePermission';

afterEach(() => {
  // renderHook unmounts its own instance; nothing shared to reset.
});

const asked = (state: NoticePermissionRequestOutcome['state'], asked = true) => ({ asked, state });

function heldSession() {
  return renderHook(() => useNoticePermissionSession()).result.current;
}

describe('useNoticePermissionSession', () => {
  test('an unlock waits in the gate and is taken once; with none waiting, taking spends nothing', () => {
    const session = heldSession();
    expect(session.takeUnlock()).toBe(false);
    act(() => session.unlockHappened());
    expect(session.takeUnlock()).toBe(true);
    expect(session.takeUnlock()).toBe(false);
  });

  test('the trigger is spent once per session, whatever follows it', () => {
    const session = heldSession();
    act(() => session.unlockHappened());
    expect(session.takeUnlock()).toBe(true);
    // A later lock→unlock cycle is taken and dropped.
    act(() => session.unlockHappened());
    expect(session.takeUnlock()).toBe(false);
    act(() => session.unlockHappened());
    expect(session.takeUnlock()).toBe(false);
  });

  test('the ask stands, is busy once, and only a change commits', () => {
    const session = heldSession();
    act(() => session.openAsk());
    expect(session.panel).toEqual({ kind: 'ask', busy: false });
    act(() => session.openAsk());
    expect(session.panel).toEqual({ kind: 'ask', busy: false });
    act(() => session.setAskBusy(true));
    expect(session.panel).toEqual({ kind: 'ask', busy: true });
    act(() => session.setAskBusy(true));
    expect(session.panel).toEqual({ kind: 'ask', busy: true });
  });

  test('an authorized answer closes the ask', () => {
    const session = heldSession();
    act(() => session.openAsk());
    act(() => session.finishRequest(asked('authorized')));
    expect(session.panel).toBeNull();
  });

  test('denied, quiet and unknown become the outcome note; only those count', () => {
    const session = heldSession();
    for (const state of ['denied', 'quiet', 'unknown'] as const) {
      act(() => session.openAsk());
      act(() => session.finishRequest(asked(state)));
      expect(session.panel).toEqual({ kind: 'outcome', note: state });
      act(() => session.closePanel());
    }
    // macOS was not really asked (asked false, or an odd state): the honest could-not-ask words.
    act(() => session.openAsk());
    act(() => session.finishRequest(asked('not_determined', false)));
    expect(session.panel).toEqual({ kind: 'outcome', note: null });
  });

  test('a rejected request leaves the could-not-ask outcome, never a silent ask', () => {
    const session = heldSession();
    act(() => session.openAsk());
    act(() => session.requestFailed());
    expect(session.panel).toEqual({ kind: 'outcome', note: null });
  });

  test('suppress (a lock, the switch off) clears the panel and keeps the trigger spent', () => {
    const session = heldSession();
    act(() => session.unlockHappened());
    expect(session.takeUnlock()).toBe(true);
    act(() => session.openAsk());
    act(() => session.suppress());
    expect(session.panel).toBeNull();
    act(() => session.unlockHappened());
    expect(session.takeUnlock()).toBe(false);
  });

  test('an answer that lands after the panel is gone reopens nothing (lock mid-request)', () => {
    const session = heldSession();
    act(() => session.openAsk());
    act(() => session.suppress());
    act(() => session.finishRequest(asked('denied')));
    act(() => session.requestFailed());
    expect(session.panel).toBeNull();
  });

  test('Not now closes without a trace', () => {
    const session = heldSession();
    act(() => session.openAsk());
    act(() => session.closePanel());
    expect(session.panel).toBeNull();
    act(() => session.openAsk());
    expect(session.panel).toEqual({ kind: 'ask', busy: false });
  });

  test('the guards read the live panel, not a stale one (duplicate clicks)', () => {
    const request = mock(() => Promise.resolve(asked('authorized')));
    const session = heldSession();
    act(() => session.openAsk());
    // What the component does per click: the live panel, never the click's stale one.
    const tryContinue = () => {
      const shown = session.panel;
      if (shown?.kind !== 'ask' || shown.busy) return;
      session.setAskBusy(true);
      void request();
    };
    tryContinue();
    tryContinue();
    expect(request).toHaveBeenCalledTimes(1);
    expect(session.panel).toEqual({ kind: 'ask', busy: true });
  });
});

// The Windows read-only status (WI-998): one read per port, refreshed when the dialog's next
// mount binds the port again, a failed read claiming nothing, and no way to ask — the interface
// has no request on it at all.
describe('useWindowsNoticePermissionStatus', () => {
  const portOf = (answer: () => Promise<NoticePermissionState>) => ({ read: mock(answer) });

  test('one read per port; the answer lands exactly as the command answered it', async () => {
    const port = portOf(() => Promise.resolve<NoticePermissionState>('denied'));
    const { result } = renderHook(() => useWindowsNoticePermissionStatus(port));
    expect(result.current).toEqual({ state: null, failed: false, asking: false });
    await act(async () => {});
    expect(result.current).toEqual({ state: 'denied', failed: false, asking: false });
    expect(port.read).toHaveBeenCalledTimes(1);
  });

  test('a failed read claims nothing', async () => {
    const port = portOf(() => Promise.reject(new Error('the read failed')));
    const { result } = renderHook(() => useWindowsNoticePermissionStatus(port));
    await act(async () => {});
    expect(result.current).toEqual({ state: null, failed: true, asking: false });
    expect(port.read).toHaveBeenCalledTimes(1);
  });

  test('no port, no read', async () => {
    const { result } = renderHook(() => useWindowsNoticePermissionStatus(null));
    await act(async () => {});
    expect(result.current).toEqual({ state: null, failed: false, asking: false });
  });

  test('an answer that lands after the mount died changes nothing', async () => {
    let resolve!: (state: NoticePermissionState) => void;
    const port = portOf(() => new Promise<NoticePermissionState>((res) => (resolve = res)));
    const { result, unmount } = renderHook(() => useWindowsNoticePermissionStatus(port));
    unmount();
    await act(async () => resolve('authorized'));
    expect(result.current).toEqual({ state: null, failed: false, asking: false });
  });

  test('the next open’s port re-reads: deny→enable shows without a restart', async () => {
    const first = portOf(() => Promise.resolve<NoticePermissionState>('denied'));
    const second = portOf(() => Promise.resolve<NoticePermissionState>('authorized'));
    const { result, rerender } = renderHook(({ port }) => useWindowsNoticePermissionStatus(port), {
      initialProps: { port: first },
    });
    await act(async () => {});
    expect(result.current.state).toBe('denied');
    rerender({ port: second });
    await act(async () => {});
    expect(result.current).toEqual({ state: 'authorized', failed: false, asking: false });
    expect(first.read).toHaveBeenCalledTimes(1);
    expect(second.read).toHaveBeenCalledTimes(1);
  });
});
