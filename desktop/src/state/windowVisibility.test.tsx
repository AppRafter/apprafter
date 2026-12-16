// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The app-lifetime window-visibility store (WI-816, §4.12 B81) against the real event wire:
// an unknown until the OS speaks, the snapshot carried as it is, retention in the module
// store across a host unmount (the lock/unlock retention mechanism), StrictMode's double
// subscription leaving no listener behind, the late unlisten, and the bounded refusal.
import { afterEach, beforeEach, describe, expect, test } from 'bun:test';
import { emit } from '@tauri-apps/api/event';
import { clearMocks, mockIPC, mockWindows } from '@tauri-apps/api/mocks';
import { act, cleanup, render, screen } from '@testing-library/react';
import { StrictMode } from 'react';
import { WINDOW_VISIBILITY } from '../ipc/generated/events';
import type { WindowVisibility } from '../ipc/generated/WindowVisibility';
import { settleIpc, until } from '../test/settle';
import {
  resetWindowVisibility,
  startWindowVisibility,
  useWindowVisibility,
  WindowVisibilityHost,
} from './windowVisibility';

let seen: (WindowVisibility | null)[] = [];

function Probe(): null {
  seen.push(useWindowVisibility());
  return null;
}

beforeEach(() => {
  resetWindowVisibility();
  seen = [];
  mockWindows('main');
  mockIPC(() => null, { shouldMockEvents: true });
});

afterEach(async () => {
  cleanup();
  await act(async () => {
    await Promise.resolve();
  });
  await settleIpc();
  // This file sets the module's own facts: leave none behind for a later file.
  resetWindowVisibility();
  clearMocks();
});

describe('the window-visibility store', () => {
  test('until the OS speaks the answer is unknown, and no fact is invented', () => {
    render(
      <WindowVisibilityHost>
        <Probe />
      </WindowVisibilityHost>,
    );
    expect(seen.length).toBeGreaterThan(0);
    expect(seen.every((visibility) => visibility === null)).toBe(true);
    expect(screen.queryByText(/visible/i)).toBeNull();
  });

  test('a native snapshot is carried as it is; a null minimized stays null', async () => {
    render(
      <WindowVisibilityHost>
        <Probe />
      </WindowVisibilityHost>,
    );
    await act(async () => {
      await emit(WINDOW_VISIBILITY, { visible: true, minimized: null });
    });
    expect(seen.at(-1)).toEqual({ visible: true, minimized: null });
    await act(async () => {
      await emit(WINDOW_VISIBILITY, { visible: false, minimized: true });
    });
    expect(seen.at(-1)).toEqual({ visible: false, minimized: true });
    await act(async () => {
      await emit(WINDOW_VISIBILITY, { visible: false, minimized: null });
    });
    expect(seen.at(-1)).toEqual({ visible: false, minimized: null });
  });

  test('the last facts survive the host unmount: the lock does not lose them', async () => {
    const view = render(
      <WindowVisibilityHost>
        <Probe />
      </WindowVisibilityHost>,
    );
    await act(async () => {
      await emit(WINDOW_VISIBILITY, { visible: false, minimized: true });
    });
    view.unmount();
    render(
      <WindowVisibilityHost>
        <Probe />
      </WindowVisibilityHost>,
    );
    expect(seen.at(-1)).toEqual({ visible: false, minimized: true });
  });

  test('StrictMode double mount subscribes cleanly and delivers the snapshot', async () => {
    render(
      <StrictMode>
        <WindowVisibilityHost>
          <Probe />
        </WindowVisibilityHost>
      </StrictMode>,
    );
    await act(async () => {
      await emit(WINDOW_VISIBILITY, { visible: true, minimized: false });
    });
    expect(seen.at(-1)).toEqual({ visible: true, minimized: false });
    cleanup();
    await act(async () => {
      await emit(WINDOW_VISIBILITY, { visible: false, minimized: false });
    });
    // The unmounted probes saw nothing more; the store simply holds the last fact.
    expect(seen.at(-1)).toEqual({ visible: true, minimized: false });
  });

  test('a listener whose start resolves after its cleanup is unlistened at once', async () => {
    // Hold the wire's answer, clean the subscription up, then let the answer land: the
    // late listener must be removed before it ever heard an event.
    let release: (() => void) | null = null;
    const gate = new Promise<void>((resolve) => {
      release = resolve;
    });
    const internals = (
      window as unknown as {
        __TAURI_INTERNALS__: { invoke: (cmd: string, args?: unknown) => unknown };
      }
    ).__TAURI_INTERNALS__;
    const invoke = internals.invoke;
    let unlistenAsked = 0;
    internals.invoke = (cmd: string, args?: unknown) => {
      if (cmd === 'plugin:event|listen') {
        return gate.then(() => invoke(cmd, args));
      }
      if (cmd === 'plugin:event|unlisten') unlistenAsked += 1;
      return invoke(cmd, args);
    };
    const stop = startWindowVisibility();
    stop();
    await act(async () => {
      release?.();
      await gate;
      await Promise.resolve();
    });
    expect(unlistenAsked).toBeGreaterThan(0);
  });

  test('a retired callback cannot publish while its native unlisten is still pending', async () => {
    render(<Probe />);
    const internals = (
      window as unknown as {
        __TAURI_INTERNALS__: { invoke: (cmd: string, args?: unknown) => unknown };
      }
    ).__TAURI_INTERNALS__;
    const invoke = internals.invoke;
    let release: (() => void) | undefined;
    const gate = new Promise<void>((resolve) => {
      release = resolve;
    });
    internals.invoke = (cmd, args) => {
      const answer = invoke(cmd, args);
      // Native listener exists already, but JS has not received its unlisten yet.
      return cmd === 'plugin:event|listen' ? gate.then(() => answer) : answer;
    };
    let ready = 0;
    const stop = startWindowVisibility(() => {
      ready++;
    });
    stop();
    await act(async () => {
      await emit(WINDOW_VISIBILITY, { visible: true, minimized: false });
    });
    expect(seen.at(-1)).toBeNull();
    await act(async () => {
      release?.();
      await gate;
    });
    expect(ready).toBe(0);
  });

  test('an unanswered registration has a bounded reveal path and ignores its late result', async () => {
    const internals = (
      window as unknown as {
        __TAURI_INTERNALS__: { invoke: (cmd: string, args?: unknown) => unknown };
      }
    ).__TAURI_INTERNALS__;
    const invoke = internals.invoke;
    let release: (() => void) | undefined;
    const gate = new Promise<void>((resolve) => {
      release = resolve;
    });
    internals.invoke = (cmd, args) =>
      cmd === 'plugin:event|listen' ? gate.then(() => invoke(cmd, args)) : invoke(cmd, args);
    let ready = 0;
    const errors: unknown[] = [];
    const original = console.error;
    console.error = (error) => errors.push(error);
    const stop = startWindowVisibility(() => {
      ready++;
    }, 0);
    try {
      await until('the bounded attempt releases reveal', () => ready === 1);
      await act(async () => {
        release?.();
        await gate;
      });
      expect(ready).toBe(1);
      expect(errors).toHaveLength(1);
    } finally {
      stop();
      console.error = original;
    }
  });

  test('a refused subscription is bounded: logged once, the answer stays unknown', async () => {
    const internals = (
      window as unknown as {
        __TAURI_INTERNALS__: { invoke: (cmd: string, args?: unknown) => unknown };
      }
    ).__TAURI_INTERNALS__;
    const invoke = internals.invoke;
    internals.invoke = (cmd: string, args?: unknown) => {
      if (cmd === 'plugin:event|listen') return Promise.reject('the wire refused');
      return invoke(cmd, args);
    };
    const errors: unknown[] = [];
    const original = console.error;
    console.error = (...parts: unknown[]) => errors.push(parts);
    try {
      render(
        <WindowVisibilityHost>
          <Probe />
        </WindowVisibilityHost>,
      );
      await act(async () => {
        await Promise.resolve();
        await Promise.resolve();
      });
      expect(errors.length).toBe(1);
      expect(seen.every((visibility) => visibility === null)).toBe(true);
    } finally {
      console.error = original;
    }
  });
});
