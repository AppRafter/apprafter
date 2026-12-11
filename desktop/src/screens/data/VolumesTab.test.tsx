// SPDX-License-Identifier: FSL-1.1-Apache-2.0
import { afterEach, beforeEach, describe, expect, test } from 'bun:test';
import { emit } from '@tauri-apps/api/event';
import { clearMocks } from '@tauri-apps/api/mocks';
import { act, screen, within } from '@testing-library/react';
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
import type { AppNavigationTarget } from '../apps/AppsScreenHost';
import { createReadTabPreviewOwner } from '../readTab/ReadTabPreview';
import { DataScreenHost } from './DataScreenHost';

let stopVisibility: (() => void) | null = null;

function mountDataHost(
  target = 'prod-eu',
  onOpenApp?: (target: AppNavigationTarget) => void,
): void {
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
      onOpenApp={onOpenApp}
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

describe('VolumesTab flows (D.8b)', () => {
  test('renders D29 host capacity scope and warning, disables Remove when bound, and navigates from Bound claims', async () => {
    const user = userEvent.setup();
    const jumped: AppNavigationTarget[] = [];
    mountDataHost('prod-eu', (nav) => jumped.push(nav));
    await act(async () => {
      await emit(WINDOW_VISIBILITY, { visible: true, minimized: null } satisfies WindowVisibility);
    });
    await user.click(screen.getByRole('tab', { name: /Shared volumes/ }));

    const boundCell = await screen.findByText('uploads');
    const boundRow = boundCell.closest('tr');
    if (boundRow === null) throw new Error('missing bound volume row');
    expect(within(boundRow).getByText(/host disk/i)).toBeDefined();
    expect(within(boundRow).getByText('Capacity warning')).toBeDefined();
    expect(
      (within(boundRow).getByRole('button', { name: 'Remove' }) as HTMLButtonElement).disabled,
    ).toBe(true);

    await user.click(within(boundRow).getByRole('button', { name: 'Inspect' }));
    const detail = await screen.findByRole('region', { name: 'SharedVolume media/uploads' });
    expect(await screen.findByText(/Host disk is above 80%/)).toBeDefined();
    await user.click(within(detail).getByRole('button', { name: 'web-prod / web' }));
    expect(jumped).toEqual([
      { registration: 'web-prod', workload: 'web', project: 'apps', namespace: 'media' },
    ]);
  });

  test('creates a SharedVolume through bounded review and removes it with requireText', async () => {
    const user = userEvent.setup();
    mountDataHost('prod-eu');
    await act(async () => {
      await emit(WINDOW_VISIBILITY, { visible: true, minimized: null } satisfies WindowVisibility);
    });
    await user.click(screen.getByRole('tab', { name: /Shared volumes/ }));
    await screen.findByText('uploads');

    await user.click(screen.getByRole('button', { name: 'Create volume' }));
    const dialog = await screen.findByRole('dialog', { name: 'Create shared volume' });
    await user.type(within(dialog).getByLabelText('Name'), 'scratch-vol');
    await user.click(within(dialog).getByRole('button', { name: 'Review plan' }));

    const confirm = await screen.findByRole('dialog', {
      name: 'Create shared volume default/scratch-vol',
    });
    await user.click(within(confirm).getByRole('button', { name: 'Create volume' }));
    await user.click(await screen.findByRole('button', { name: 'Done' }));
    expect(await screen.findByText('scratch-vol')).toBeDefined();

    const targetRow = screen.getByText('scratch-vol').closest('tr');
    if (targetRow === null) throw new Error('missing newly created volume row');
    await user.click(within(targetRow).getByRole('button', { name: 'Remove' }));

    const removeConfirm = await screen.findByRole('dialog', {
      name: 'Remove shared volume default/scratch-vol',
    });
    await user.type(within(removeConfirm).getByRole('textbox'), 'scratch-vol');
    await user.click(within(removeConfirm).getByRole('button', { name: 'Remove volume' }));
    await user.click(await screen.findByRole('button', { name: 'Done' }));
    expect(screen.queryByText('scratch-vol') === null).toBe(true);
  });

  test('scopes SharedVolumes list read by server namespace when applied', async () => {
    const user = userEvent.setup();
    mountDataHost('prod-eu');
    await act(async () => {
      await emit(WINDOW_VISIBILITY, { visible: true, minimized: null } satisfies WindowVisibility);
    });
    await user.click(screen.getByRole('tab', { name: /Shared volumes/ }));
    await screen.findByText('uploads');

    await user.type(screen.getByLabelText('Scope read to namespace'), 'missing-ns');
    await user.click(screen.getByRole('button', { name: 'Apply' }));
    expect(await screen.findByText('No shared volumes')).toBeDefined();

    await user.click(screen.getByRole('button', { name: 'All namespaces' }));
    expect(await screen.findByText('uploads')).toBeDefined();
  });
});
