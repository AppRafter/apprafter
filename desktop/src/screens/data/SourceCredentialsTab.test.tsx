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

function mountCredsHost(target = 'prod-eu'): void {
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

describe('SourceCredentialsTab flows (D.8d)', () => {
  test('inspects credential detail, adds credential with GHCR inference, rotates token, and removes with force opt-in', async () => {
    const user = userEvent.setup();
    mountCredsHost('prod-eu');
    await act(async () => {
      await emit(WINDOW_VISIBILITY, { visible: true, minimized: null } satisfies WindowVisibility);
    });
    await user.click(screen.getByRole('tab', { name: /Source credentials/ }));

    const acmeCell = await screen.findByText('gh-acme');
    const acmeRow = acmeCell.closest('tr');
    if (acmeRow === null) throw new Error('missing gh-acme row');
    expect(within(acmeRow).queryByRole('button', { name: 'Inspect' }) === null).toBe(true);
    expect(within(acmeRow).getByRole('button', { name: 'Rotate' })).toBeDefined();
    expect(within(acmeRow).getByRole('button', { name: 'Remove' })).toBeDefined();
    await user.click(acmeRow);

    const detailRegion = await screen.findByRole('region', {
      name: 'SourceCredential prod-eu/gh-acme',
    });
    expect(within(detailRegion).getByText(/srccred-gh-acme-material.*sealed/)).toBeDefined();
    expect(within(detailRegion).getByText(/GitPresent=True/)).toBeDefined();

    // Closing detail then clicking Rotate opens the Rotate modal without opening Inspect detail.
    await user.click(within(detailRegion).getByRole('button', { name: 'Close' }));
    expect(
      screen.queryByRole('region', { name: 'SourceCredential prod-eu/gh-acme' }) === null,
    ).toBe(true);

    // Add flow with GHCR inference + token validation refusal -> skip opt-in -> zero token leak
    await user.click(screen.getByRole('button', { name: 'Add credential' }));
    const addDialog = await screen.findByRole('dialog', { name: 'Add source credential' });
    await user.type(within(addDialog).getByLabelText('Name'), 'gh-new');
    await user.clear(within(addDialog).getByLabelText('Repository URL prefix'));
    await user.type(
      within(addDialog).getByLabelText('Repository URL prefix'),
      'https://github.com/MixedCaseOrg',
    );
    expect(within(addDialog).getByText('ghcr.io/mixedcaseorg/')).toBeDefined();

    const shortSentinel = 'SECRET_PAT_SHORT';
    await user.type(within(addDialog).getByLabelText('Token / password'), shortSentinel);
    await user.click(within(addDialog).getByRole('button', { name: 'Review plan' }));
    expect(await within(addDialog).findByText(/length .* < 20/i)).toBeDefined();

    await user.click(
      within(addDialog).getByRole('checkbox', { name: /Skip token format validation/i }),
    );
    await user.click(within(addDialog).getByRole('button', { name: 'Review plan' }));

    const addConfirm = await screen.findByRole('dialog', {
      name: 'Add source credential · gh-new',
    });
    expect(addConfirm.textContent?.includes(shortSentinel)).toBe(false);
    expect(
      within(addConfirm).getAllByText(/ghcr\.io\/mixedcaseorg\//).length,
    ).toBeGreaterThanOrEqual(1);
    await user.click(within(addConfirm).getByRole('button', { name: 'Add credential' }));
    await user.click(await screen.findByRole('button', { name: 'Done' }));
    expect(await screen.findByText('gh-new')).toBeDefined();

    // Rotate flow
    const newRow = screen.getByText('gh-new').closest('tr');
    if (newRow === null) throw new Error('missing gh-new row');
    await user.click(within(newRow).getByRole('button', { name: 'Rotate' }));
    const rotDialog = await screen.findByRole('dialog', { name: /Rotate token/ });
    const rotToken = `ghp_${'r'.repeat(36)}`;
    await user.type(within(rotDialog).getByLabelText('New token / password'), rotToken);
    await user.click(within(rotDialog).getByRole('button', { name: 'Review plan' }));
    const rotConfirm = await screen.findByRole('dialog', {
      name: 'Rotate source credential · gh-new',
    });
    expect(rotConfirm.textContent?.includes(rotToken)).toBe(false);
    await user.click(within(rotConfirm).getByRole('button', { name: 'Rotate token' }));
    await user.click(await screen.findByRole('button', { name: 'Done' }));
    expect(await screen.findByText(/re-derives the Argo repo-cred/i)).toBeDefined();

    // Remove dependent gh-acme: refused until explicit force opt-in, then requires name confirmation
    const acmeRowAfter = screen.getByText('gh-acme').closest('tr');
    if (acmeRowAfter === null) throw new Error('missing gh-acme row before remove');
    await user.click(within(acmeRowAfter).getByRole('button', { name: 'Remove' }));
    const blockModal = await screen.findByRole('dialog', {
      name: 'Remove source credential · gh-acme',
    });
    expect(
      await within(blockModal).findByText(/used by Argo CD Application\(s\): shop-prod/i),
    ).toBeDefined();
    await user.click(
      within(blockModal).getByRole('button', {
        name: /Force remove despite dependent applications/i,
      }),
    );
    const remConfirm = await screen.findByRole('dialog', {
      name: 'Remove source credential · gh-acme',
    });
    await user.type(within(remConfirm).getByRole('textbox'), 'gh-acme');
    await user.click(within(remConfirm).getByRole('button', { name: 'Remove credential' }));
    await user.click(await screen.findByRole('button', { name: 'Done' }));
    await waitFor(() => {
      expect(screen.queryByText('gh-acme') === null).toBe(true);
    });
  });
});
