// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The notifier's payloadless hints (WI-815): `inbox-changed` and `pulse-changed` reach their
// handler with no payload to trust, and the unlisten really stops them.
import { afterEach, beforeEach, describe, expect, test } from 'bun:test';
import { emit } from '@tauri-apps/api/event';
import { clearMocks, mockIPC, mockWindows } from '@tauri-apps/api/mocks';
import { settleIpc } from '../test/settle';
import { onInboxChanged, onPulseChanged, onWindowVisibility } from './events';
import { INBOX_CHANGED, PULSE_CHANGED, WINDOW_VISIBILITY } from './generated/events';
import type { WindowVisibility } from './generated/WindowVisibility';

describe('the notifier hint events (WI-815)', () => {
  beforeEach(() => {
    mockWindows('main');
    mockIPC(() => null, { shouldMockEvents: true });
  });
  afterEach(async () => {
    await settleIpc();
    clearMocks();
  });

  test('inbox-changed reaches the handler; the unlisten stops it', async () => {
    let inboxHints = 0;
    const unlisten = await onInboxChanged(() => {
      inboxHints += 1;
    });
    await emit(INBOX_CHANGED, null);
    expect(inboxHints).toBe(1);
    await unlisten();
    await emit(INBOX_CHANGED, null);
    expect(inboxHints).toBe(1);
  });

  test('pulse-changed reaches the handler; the unlisten stops it', async () => {
    let pulseHints = 0;
    const unlisten = await onPulseChanged(() => {
      pulseHints += 1;
    });
    await emit(PULSE_CHANGED, null);
    expect(pulseHints).toBe(1);
    await unlisten();
    await emit(PULSE_CHANGED, null);
    expect(pulseHints).toBe(1);
  });
});

describe('the window-visibility event (WI-816, §4.12 B81)', () => {
  beforeEach(() => {
    mockWindows('main');
    mockIPC(() => null, { shouldMockEvents: true });
  });
  afterEach(async () => {
    await settleIpc();
    clearMocks();
  });

  test('every native snapshot reaches the handler whole; the unlisten stops it', async () => {
    const seen: WindowVisibility[] = [];
    const unlisten = await onWindowVisibility((visibility) => seen.push(visibility));
    await emit(WINDOW_VISIBILITY, { visible: true, minimized: null });
    await emit(WINDOW_VISIBILITY, { visible: false, minimized: true });
    expect(seen).toEqual([
      { visible: true, minimized: null },
      { visible: false, minimized: true },
    ]);
    await unlisten();
    await emit(WINDOW_VISIBILITY, { visible: true, minimized: false });
    expect(seen).toHaveLength(2);
  });
});
