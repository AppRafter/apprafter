// SPDX-License-Identifier: FSL-1.1-Apache-2.0
import { afterEach, beforeEach, describe, expect, test } from 'bun:test';
import { emit } from '@tauri-apps/api/event';
import { clearMocks } from '@tauri-apps/api/mocks';
import { act, screen, waitFor, within } from '@testing-library/react';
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

function mountSecretsHost(target = 'prod-eu'): void {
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

describe('SecretsTab flows (D.8c)', () => {
  test('renders key names and consumers only and seals a secret without exposing plaintext in plan review', async () => {
    const user = userEvent.setup();
    mountSecretsHost('prod-eu');
    await act(async () => {
      await emit(WINDOW_VISIBILITY, { visible: true, minimized: null } satisfies WindowVisibility);
    });
    await user.click(screen.getByRole('tab', { name: /Secrets/ }));

    expect(await screen.findByText('app-env')).toBeDefined();
    expect(screen.getByText('DATABASE_URL')).toBeDefined();
    expect(screen.getByText('STRIPE_KEY')).toBeDefined();
    const consumerText = screen.getByText('shop-api');
    expect(consumerText.classList.contains('data-chip-text')).toBe(true);
    expect(consumerText.closest('.chip')?.getAttribute('title')).toBe('shop-api');

    const appEnvRow = screen.getByText('app-env').closest('tr');
    if (appEnvRow === null) throw new Error('missing app-env row for date assertion');
    expect(appEnvRow.textContent).not.toContain('2026-12-07T18:00:00Z');
    const actorLine = within(appEnvRow).getByText('by apprafter-desktop');
    const sealedCell = actorLine.closest('td');
    expect(sealedCell?.getAttribute('title')).toContain('UTC: 2026-12-07T18:00:00Z');
    expect(sealedCell?.getAttribute('title')).toContain('by apprafter-desktop');

    await user.click(screen.getByRole('button', { name: 'Seal secret' }));
    const dialog = await screen.findByRole('dialog', { name: 'Seal secret' });

    const sentinel = 'TOP_SECRET_SENTINEL_9981';
    await user.type(within(dialog).getByLabelText('Name'), 'billing-env');
    await user.clear(within(dialog).getByLabelText('Namespace'));
    await user.type(within(dialog).getByLabelText('Namespace'), 'missing-ns');
    await user.type(within(dialog).getByLabelText('Key 1'), 'API_TOKEN');
    await user.type(within(dialog).getByLabelText('Value 1'), sentinel);
    await user.click(within(dialog).getByRole('button', { name: 'Review plan' }));

    expect(await within(dialog).findByText(/does not exist on the cluster/i)).toBeDefined();
    await user.click(
      within(dialog).getByRole('checkbox', { name: /Create missing namespace 'missing-ns'/i }),
    );
    await user.click(within(dialog).getByRole('button', { name: 'Review plan' }));

    const confirm = await screen.findByRole('dialog', {
      name: 'Seal secret · missing-ns/billing-env',
    });
    expect(confirm.textContent?.includes(sentinel)).toBe(false);
    expect(within(confirm).getByText(/Seals key names only \(API_TOKEN\)/)).toBeDefined();

    await user.click(within(confirm).getByRole('button', { name: 'Seal secret' }));
    await user.click(await screen.findByRole('button', { name: 'Done' }));
    expect(await screen.findByText('billing-env')).toBeDefined();
  });

  test('warns on full key replacement, shows consumer restart advisory, and removes a secret', async () => {
    const user = userEvent.setup();
    mountSecretsHost('prod-eu');
    await act(async () => {
      await emit(WINDOW_VISIBILITY, { visible: true, minimized: null } satisfies WindowVisibility);
    });
    await user.click(screen.getByRole('tab', { name: /Secrets/ }));

    const row = (await screen.findByText('app-env')).closest('tr');
    if (row === null) throw new Error('missing app-env row');
    await user.click(within(row).getByRole('button', { name: 'Re-seal' }));

    const dialog = await screen.findByRole('dialog', { name: /Re-seal secret/ });
    expect(within(dialog).getByText(/Full replacement notice/i)).toBeDefined();
    expect((within(dialog).getByLabelText('Key 1') as HTMLInputElement).value).toBe('DATABASE_URL');
    expect((within(dialog).getByLabelText('Key 2') as HTMLInputElement).value).toBe('STRIPE_KEY');
    await user.type(within(dialog).getByLabelText('Value 1'), 'NEW_SECRET_VAL');
    await user.type(within(dialog).getByLabelText('Value 2'), 'STRIPE_NEW_VAL');
    await user.click(within(dialog).getByRole('button', { name: 'Review plan' }));

    const confirm = await screen.findByRole('dialog', { name: 'Seal secret · shop/app-env' });
    expect(within(confirm).getByText(/replacing entire secret/i)).toBeDefined();
    expect(confirm.textContent?.includes('NEW_SECRET_VAL')).toBe(false);
    await user.click(within(confirm).getByRole('button', { name: 'Seal secret' }));
    await user.click(await screen.findByRole('button', { name: 'Done' }));

    expect(await screen.findByText(/restart their workloads/i)).toBeDefined();

    const updatedRow = (await screen.findByText('app-env')).closest('tr');
    if (updatedRow === null) throw new Error('missing app-env row before remove');
    await user.click(within(updatedRow).getByRole('button', { name: 'Remove' }));

    const removeConfirm = await screen.findByRole('dialog', {
      name: 'Remove secret · shop/app-env',
    });
    expect(within(removeConfirm).getByText(/Consuming applications reference/i)).toBeDefined();
    await user.type(within(removeConfirm).getByRole('textbox'), 'app-env');
    await user.click(within(removeConfirm).getByRole('button', { name: 'Remove secret' }));
    await user.click(await screen.findByRole('button', { name: 'Done' }));
    await waitFor(() => {
      expect(screen.queryByText('app-env') === null).toBe(true);
    });
  });

  test('scopes SealedSecrets list by server namespace and supports --type + --stdout YAML export', async () => {
    const user = userEvent.setup();
    mountSecretsHost('prod-eu');
    await act(async () => {
      await emit(WINDOW_VISIBILITY, { visible: true, minimized: null } satisfies WindowVisibility);
    });
    await user.click(screen.getByRole('tab', { name: /Secrets/ }));
    await screen.findByText('app-env');

    // Namespace scoping filters reads on the wire
    await user.type(screen.getByLabelText('Scope read to namespace'), 'empty-ns');
    await user.click(screen.getByRole('button', { name: 'Apply' }));
    expect(await screen.findByText('No sealed secrets')).toBeDefined();

    await user.click(screen.getByRole('button', { name: 'All namespaces' }));
    expect(await screen.findByText('app-env')).toBeDefined();

    // Seal with --type kubernetes.io/tls and --stdout (no cluster mutation)
    await user.click(screen.getByRole('button', { name: 'Seal secret' }));
    const dialog = await screen.findByRole('dialog', { name: 'Seal secret' });
    await user.type(within(dialog).getByLabelText('Name'), 'origin-cert');
    await user.clear(within(dialog).getByLabelText('Namespace'));
    await user.type(within(dialog).getByLabelText('Namespace'), 'missing-ns');
    await user.click(within(dialog).getByRole('button', { name: 'kubernetes.io/tls' }));
    await user.click(
      within(dialog).getByRole('checkbox', {
        name: /Render YAML only \(--stdout/,
      }),
    );
    await user.type(within(dialog).getByLabelText('Key 1'), 'tls.key');
    await user.type(within(dialog).getByLabelText('Value 1'), 'PRIVATE_KEY');
    await user.click(within(dialog).getByRole('button', { name: 'Review plan' }));

    const confirm = await screen.findByRole('dialog', {
      name: 'Render SealedSecret YAML · missing-ns/origin-cert',
    });
    await user.click(within(confirm).getByRole('button', { name: 'Seal secret' }));

    const renderedModal = await screen.findByRole('dialog', {
      name: 'Rendered SealedSecret YAML · missing-ns/origin-cert',
    });
    const yamlBlock = within(renderedModal).getByLabelText('Rendered SealedSecret YAML');
    expect(yamlBlock.textContent).toContain('kind: SealedSecret');
    expect(yamlBlock.textContent).toContain('type: kubernetes.io/tls');
    expect(yamlBlock.textContent?.includes('PRIVATE_KEY')).toBe(false);
    await user.click(within(renderedModal).getByRole('button', { name: 'Done' }));
    expect(screen.queryByText('origin-cert')).toBeNull();
  });
});
