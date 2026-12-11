// SPDX-License-Identifier: FSL-1.1-Apache-2.0
import { afterEach, beforeEach, describe, expect, test } from 'bun:test';
import { clearMocks } from '@tauri-apps/api/mocks';
import { screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import * as api from '../../ipc/api';
import { D5_FIXTURES } from '../../ipc/generated/fixtures/d5-reports';
import { H1_SCREEN_FIXTURES } from '../../ipc/generated/fixtures/h1-screens';
import type { LiveRead } from '../../ipc/generated/LiveRead';
import type { PlatformReport } from '../../ipc/generated/PlatformReport';
import { installMockIpc } from '../../ipc/mock';
import { resetOperations } from '../../ipc/operations';
import { renderScreen } from '../../test/screens';
import { settleIpc } from '../../test/settle';
import { PlatformScreenHost } from './PlatformScreenHost';

const NOW = D5_FIXTURES.at + 60_000;
const ACTIONS = {
  retry: () => {},
  doctor: () => {},
  openTarget: () => {},
  toolchain: () => {},
};

beforeEach(async () => {
  installMockIpc({ opDelayMs: 0 });
  await api.unlock();
});

afterEach(async () => {
  await settleIpc();
  resetOperations();
  clearMocks();
});

describe('PlatformScreenHost (D.10 / WI-1203)', () => {
  test('runs Check updates, Autoscale, Env, Upgrade, Freeze/Unfreeze, and Rescue cleanly', async () => {
    const user = userEvent.setup();
    let refreshed = 0;
    const reached = D5_FIXTURES.platform['platform-stack'] as unknown as LiveRead<PlatformReport>;

    renderScreen(
      <PlatformScreenHost
        target="prod-eu"
        now={NOW}
        lastContact={D5_FIXTURES.at}
        actions={ACTIONS}
        read={{ status: 'ready', value: reached }}
        onRefreshPlatform={() => {
          refreshed += 1;
        }}
      />,
    );

    // Check updates runs upstream recheck and refreshes
    await user.click(screen.getByRole('button', { name: 'Check updates' }));
    expect(await screen.findByText('Upstream check complete')).toBeDefined();
    expect(refreshed).toBe(1);

    // Change autoscaling to up-only
    const [autoscaleChangeBtn, envChangeBtn] = screen.getAllByRole('button', { name: 'Change' });
    if (autoscaleChangeBtn === undefined || envChangeBtn === undefined) {
      throw new Error('missing Change buttons');
    }
    await user.click(autoscaleChangeBtn);
    await user.click(screen.getByRole('radio', { name: /Up-only/i }));
    await user.click(screen.getByRole('button', { name: 'Review plan' }));
    await user.click(await screen.findByRole('button', { name: 'Apply autoscale mode' }));
    expect(await screen.findByText('Autoscaling set to up-only')).toBeDefined();

    // Change default environment
    await user.click(screen.getAllByRole('button', { name: 'Change' })[1] ?? envChangeBtn);
    const envInput = screen.getByLabelText('Default environment');
    await user.clear(envInput);
    await user.type(envInput, 'staging');
    await user.click(screen.getByRole('button', { name: 'Review plan' }));
    await user.click(await screen.findByRole('button', { name: 'Apply default environment' }));
    expect(await screen.findByText('Default environment set to staging')).toBeDefined();

    // Freeze cilium
    await user.click(screen.getByRole('button', { name: 'Freeze component' }));
    await user.type(screen.getByLabelText('Component name'), 'cilium');
    await user.type(screen.getByLabelText('Version (optional)'), '1.16.5');
    await user.click(screen.getByRole('button', { name: 'Review freeze plan' }));
    const freezeDialog = await screen.findByRole('dialog');
    await user.click(within(freezeDialog).getByRole('button', { name: 'Freeze component' }));
    expect(await screen.findByText('Component cilium frozen at 1.16.5')).toBeDefined();

    // Upgrade pin
    await user.click(screen.getByRole('button', { name: 'Upgrade' }));
    await user.click(screen.getByRole('radio', { name: /Pin to an explicit platform version/i }));
    await user.type(screen.getByLabelText('Target version (--to)'), '0.2.80');
    await user.click(screen.getByRole('button', { name: 'Review plan' }));
    const upgradeDialog = await screen.findByRole('dialog');
    await user.click(within(upgradeDialog).getByRole('button', { name: 'Pin version' }));
    expect(await screen.findByText('Platform pinned to 0.2.80')).toBeDefined();

    // Rescue (destructive + OS gesture mock)
    await user.click(screen.getByRole('button', { name: 'Rescue' }));
    expect(screen.getByText('Disruptive control-plane recovery')).toBeDefined();
    await user.click(screen.getByRole('button', { name: 'Review rescue plan' }));
    const dialog = await screen.findByRole('dialog');
    await user.click(within(dialog).getByRole('button', { name: 'Confirm platform rescue' }));
    await waitFor(() => {
      expect(screen.getByText('Platform rescue complete')).toBeDefined();
    });
    expect(screen.queryByRole('dialog') === null).toBe(true);
    expect(refreshed).toBeGreaterThanOrEqual(5);
  });

  test('exposes VersionCard pin/unpin, knownVersions quick-picks, component select, and HistoryCard Show all/Pin on rich stack', async () => {
    const user = userEvent.setup();
    const rich = H1_SCREEN_FIXTURES.platform[
      'platform-rich'
    ] as unknown as LiveRead<PlatformReport>;

    renderScreen(
      <PlatformScreenHost
        target="prod-eu"
        now={NOW}
        lastContact={H1_SCREEN_FIXTURES.at}
        actions={ACTIONS}
        read={{ status: 'ready', value: rich }}
        onRefreshPlatform={() => {}}
      />,
    );

    // VersionCard exposes Change pin + Unpin when already pinned
    const versionCard = screen.getByRole('region', { name: 'Version' });
    expect(within(versionCard).getByRole('button', { name: 'Change pin' })).toBeDefined();
    expect(within(versionCard).getByRole('button', { name: 'Unpin' })).toBeDefined();
    await user.click(within(versionCard).getByRole('button', { name: 'Change pin' }));
    const versionDialog = await screen.findByRole('dialog');
    expect(
      (within(versionDialog).getByLabelText('Target version (--to)') as HTMLInputElement).value,
    ).toBe('1.4.2');
    await user.click(within(versionDialog).getByRole('button', { name: /^1\.5\.0/ }));
    expect(
      (within(versionDialog).getByLabelText('Target version (--to)') as HTMLInputElement).value,
    ).toBe('1.5.0');
    await user.click(within(versionDialog).getByRole('button', { name: 'Cancel' }));

    // HistoryCard Show all toggle reveals older entries + per-row Pin button
    await user.click(screen.getByRole('button', { name: /Show all/ }));
    expect(screen.getByText('0.2.9')).toBeDefined();

    // Freeze modal exposes component <select> and "Lock at running version" quick-fill
    await user.click(screen.getByRole('button', { name: 'Freeze component' }));
    const freezeDlg = await screen.findByRole('dialog', { name: 'Freeze platform component' });
    const select = within(freezeDlg).getByLabelText('Component') as HTMLSelectElement;
    await user.selectOptions(select, 'postgres');
    await user.click(
      within(freezeDlg).getByRole('button', { name: 'Lock at running version (16.2)' }),
    );
    expect((within(freezeDlg).getByLabelText('Version (optional)') as HTMLInputElement).value).toBe(
      '16.2',
    );
    await user.click(within(freezeDlg).getByRole('button', { name: 'Cancel' }));
  });
});
