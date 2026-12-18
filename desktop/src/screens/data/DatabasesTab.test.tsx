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

function mountDatabases(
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

describe('DatabasesTab flows (D.8a)', () => {
  test('disables Remove when bound claims exist, shows Backing title, and navigates from Bound claims', async () => {
    const user = userEvent.setup();
    const jumped: AppNavigationTarget[] = [];
    mountDatabases('prod-eu', (nav) => jumped.push(nav));
    await act(async () => {
      await emit(WINDOW_VISIBILITY, { visible: true, minimized: null } satisfies WindowVisibility);
    });

    const boundCell = await screen.findByText('orders-db');
    const boundRow = boundCell.closest('tr');
    if (boundRow === null) throw new Error('missing bound database row');
    const boundRemove = within(boundRow).getByRole('button', { name: 'Remove' });
    expect((boundRemove as HTMLButtonElement).disabled).toBe(true);
    expect(within(boundRow).getByRole('button', { name: 'api-prod / api' })).toBeDefined();

    const unboundRow = screen.getByText('session-cache').closest('tr');
    if (unboundRow === null) throw new Error('missing unbound database row');
    const unboundRemove = within(unboundRow).getByRole('button', { name: 'Remove' });
    expect((unboundRemove as HTMLButtonElement).disabled).toBe(false);

    await user.click(within(boundRow).getByRole('button', { name: 'Inspect' }));
    const detail = await screen.findByRole('region', { name: 'SharedDatabase shop/orders-db' });
    const backingEl = await within(detail).findByText('cluster:orders-db-pg');
    expect(backingEl.getAttribute('title')).toBe('cluster:orders-db-pg');

    await user.click(within(detail).getByRole('button', { name: 'api-prod / api' }));
    expect(jumped).toEqual([
      { registration: 'api-prod', workload: 'api', project: 'apps', namespace: 'shop' },
    ]);
  });

  test('creates a SharedDatabase through bounded plan review and removes an unbound one with requireText', async () => {
    const user = userEvent.setup();
    mountDatabases('prod-eu');
    await act(async () => {
      await emit(WINDOW_VISIBILITY, { visible: true, minimized: null } satisfies WindowVisibility);
    });
    await screen.findByText('orders-db');

    await user.click(screen.getByRole('button', { name: 'Create database' }));
    const dialog = await screen.findByRole('dialog', { name: 'Create shared database' });
    await user.type(within(dialog).getByLabelText('Name'), 'billing-db');
    await user.click(within(dialog).getByRole('button', { name: 'Review plan' }));

    const confirmDialog = await screen.findByRole('dialog', {
      name: 'Create shared database default/billing-db',
    });
    await user.click(within(confirmDialog).getByRole('button', { name: 'Create database' }));
    await user.click(await screen.findByRole('button', { name: 'Done' }));
    expect(await screen.findByText('billing-db')).toBeDefined();

    const targetRow = screen.getByText('billing-db').closest('tr');
    if (targetRow === null) throw new Error('missing newly created database row');
    await user.click(within(targetRow).getByRole('button', { name: 'Remove' }));

    const removeConfirm = await screen.findByRole('dialog', {
      name: 'Remove shared database default/billing-db',
    });
    const typeInput = within(removeConfirm).getByRole('textbox');
    await user.type(typeInput, 'billing-db');
    await user.click(within(removeConfirm).getByRole('button', { name: 'Remove database' }));
    await user.click(await screen.findByRole('button', { name: 'Done' }));
    expect(screen.queryByText('billing-db') === null).toBe(true);
  });

  test('scopes SharedDatabases list read by server namespace when applied', async () => {
    const user = userEvent.setup();
    mountDatabases('prod-eu');
    await act(async () => {
      await emit(WINDOW_VISIBILITY, { visible: true, minimized: null } satisfies WindowVisibility);
    });
    await screen.findByText('orders-db');

    const nsInput = screen.getByLabelText('Scope read to namespace');
    await user.type(nsInput, 'empty-ns');
    await user.click(screen.getByRole('button', { name: 'Apply' }));
    expect(await screen.findByText('No shared databases')).toBeDefined();

    await user.click(screen.getByRole('button', { name: 'All namespaces' }));
    expect(await screen.findByText('orders-db')).toBeDefined();
  });

  test('Create shared database offers Size preset buttons and valid Postgres extension allowlist', async () => {
    const user = userEvent.setup();
    mountDatabases('prod-eu');
    await act(async () => {
      await emit(WINDOW_VISIBILITY, { visible: true, minimized: null } satisfies WindowVisibility);
    });
    await screen.findByText('orders-db');

    await user.click(screen.getByRole('button', { name: 'Create database' }));
    const dialog = await screen.findByRole('dialog', { name: 'Create shared database' });
    const largeBtn = within(dialog).getByRole('button', { name: 'large' });
    await user.click(largeBtn);
    expect(largeBtn.getAttribute('data-variant')).toBe('primary');
    expect(within(dialog).getByRole('button', { name: 'vector' })).toBeDefined();
    expect(within(dialog).queryByRole('button', { name: 'pgvector' })).toBeNull();
    await user.click(within(dialog).getByRole('button', { name: 'vector' }));
    expect((within(dialog).getByLabelText('PostgreSQL extensions') as HTMLInputElement).value).toBe(
      'vector',
    );
  });
});
