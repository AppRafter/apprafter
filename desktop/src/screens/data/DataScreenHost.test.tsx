// SPDX-License-Identifier: FSL-1.1-Apache-2.0
import { afterEach, beforeEach, describe, expect, test } from 'bun:test';
import { emit } from '@tauri-apps/api/event';
import { clearMocks } from '@tauri-apps/api/mocks';
import { act, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import * as api from '../../ipc/api';
import { uiErrorOf } from '../../ipc/api';
import { WINDOW_VISIBILITY } from '../../ipc/generated/events';
import type { ReadId } from '../../ipc/generated/ReadId';
import type { WindowVisibility } from '../../ipc/generated/WindowVisibility';
import { sessionScope } from '../../ipc/lifecycle';
import { installMockIpc } from '../../ipc/mock';
import { resetOperations } from '../../ipc/operations';
import { resetWindowVisibility, startWindowVisibility } from '../../state/windowVisibility';
import { renderScreen } from '../../test/screens';
import { settleIpc } from '../../test/settle';
import { createReadTabPreviewOwner } from '../readTab/ReadTabPreview';
import { DataScreenHost } from './DataScreenHost';

let stopVisibility: (() => void) | null = null;

function mountDataHost(target = 'prod-eu'): void {
  let nextId = 1;
  const owner = createReadTabPreviewOwner({
    scope: sessionScope(),
    target,
    api: {
      clusterStatus: api.clusterStatus,
      clusterTop: api.clusterTop,
      platformShow: api.platformShow,
      readCancel: api.readCancel,
      opStartNodeStatus: (() => new Promise<never>(() => {})) as never,
    },
    nextReadId: () => nextId++ as ReadId,
    errorOf: uiErrorOf,
    onCancelError: () => {},
    onCleanupError: () => {},
    receiptNow: () => 1_700_000_000_000,
  });
  renderScreen(
    <DataScreenHost
      owner={owner}
      live
      onLiveChange={() => {}}
      onOpenTarget={() => {}}
      onSecurity={() => {}}
      blocked={false}
    />,
  );
}

beforeEach(async () => {
  resetWindowVisibility();
  installMockIpc({ opDelayMs: 0 });
  await api.unlock();
  stopVisibility = startWindowVisibility();
});

afterEach(async () => {
  await settleIpc();
  stopVisibility?.();
  stopVisibility = null;
  resetWindowVisibility();
  resetOperations();
  clearMocks();
});

describe('DataScreenHost shell (D.8a)', () => {
  test('renders the four Data sub-tabs and loads Shared databases by default', async () => {
    mountDataHost('prod-eu');
    await act(async () => {
      await emit(WINDOW_VISIBILITY, { visible: true, minimized: null } satisfies WindowVisibility);
    });
    expect(screen.getByRole('tab', { name: /Shared databases/ })).toBeDefined();
    expect(screen.getByRole('tab', { name: /Shared volumes/ })).toBeDefined();
    expect(screen.getByRole('tab', { name: /Secrets/ })).toBeDefined();
    expect(screen.getByRole('tab', { name: /Source credentials/ })).toBeDefined();
    expect(await screen.findByText('orders-db')).toBeDefined();
    expect(screen.getByText('session-cache')).toBeDefined();
  });

  test('switches cleanly across the four Data sub-tabs', async () => {
    const user = userEvent.setup();
    mountDataHost('prod-eu');
    await act(async () => {
      await emit(WINDOW_VISIBILITY, { visible: true, minimized: null } satisfies WindowVisibility);
    });
    await screen.findByText('orders-db');

    await user.click(screen.getByRole('tab', { name: /Shared volumes/ }));
    expect(await screen.findByText('uploads')).toBeDefined();
    expect(screen.queryByText('orders-db') === null).toBe(true);

    await user.click(screen.getByRole('tab', { name: /Secrets/ }));
    expect(await screen.findByText('app-env')).toBeDefined();
    expect(screen.queryByText('uploads') === null).toBe(true);

    await user.click(screen.getByRole('tab', { name: /Source credentials/ }));
    expect(await screen.findByText('gh-acme')).toBeDefined();
    expect(screen.queryByText('app-env') === null).toBe(true);

    await user.click(screen.getByRole('tab', { name: /Shared databases/ }));
    expect(await screen.findByText('orders-db')).toBeDefined();
    expect(screen.queryByText('gh-acme') === null).toBe(true);
  });
});
