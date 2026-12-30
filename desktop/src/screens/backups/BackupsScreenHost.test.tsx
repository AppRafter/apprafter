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
import { BackupsScreenHost } from './BackupsScreenHost';

let stopVisibility: (() => void) | null = null;

function mountBackups(target = 'prod-eu'): void {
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
    <BackupsScreenHost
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

async function showWindow(): Promise<void> {
  await act(async () => {
    await emit(WINDOW_VISIBILITY, { visible: true, minimized: false } satisfies WindowVisibility);
  });
}

async function clickConfirmButton(
  user: ReturnType<typeof userEvent.setup>,
  name: string,
): Promise<void> {
  const btn = await waitFor(() => within(screen.getByRole('dialog')).getByRole('button', { name }));
  await user.click(btn);
}

describe('BackupsScreenHost (D.11 / WI-1207)', () => {
  test('renders configured backup status, schedule, jobs, stats, and retention warning', async () => {
    await showWindow();
    mountBackups('prod-eu');

    expect(
      await screen.findByText(
        's3:https://nbg1.your-objectstorage.com/apprafter-prod/clusters/prod-eu',
      ),
    ).toBeDefined();
    expect(document.querySelector('.page.bak-page')).not.toBeNull();
    expect(document.querySelector('.bak-kpi-strip')).not.toBeNull();
    expect(document.querySelector('.bak-overview-grid')).not.toBeNull();
    expect(screen.getByText('daily at 03:00')).toBeDefined();
    expect(screen.getByText('7d / 4w / 6m')).toBeDefined();
    expect(screen.getByText('apprafter-backup-289012')).toBeDefined();
    expect(screen.getByText('Retention policy is in check-only mode')).toBeDefined();
  });

  test('renders unconfigured state on staging and enforces DR confirmation on enable', async () => {
    const user = userEvent.setup();
    await showWindow();
    mountBackups('staging');

    expect(await screen.findByText('Scheduled backups are not configured')).toBeDefined();
    await user.click(screen.getByRole('button', { name: 'Enable scheduled backups' }));

    const dialog = await screen.findByRole('dialog');
    await user.type(
      within(dialog).getByLabelText('Bucket or s3: URL'),
      's3:https://s3.example/staging-b',
    );
    await user.click(within(dialog).getByRole('button', { name: 'Review plan' }));

    expect(
      await within(dialog).findByText(
        /explicitly confirm that your restic passphrase is saved off-cluster/i,
      ),
    ).toBeDefined();

    await user.click(
      within(dialog).getByLabelText(/saved the restic passphrase and bucket credentials/i),
    );
    await user.click(within(dialog).getByRole('button', { name: 'Review plan' }));

    await clickConfirmButton(user, 'Enable backups');
    expect(await screen.findByText('Scheduled backups enabled')).toBeDefined();
    expect(await screen.findByText('s3:https://s3.example/staging-b')).toBeDefined();
  });

  test('runs backup set, backup run, and backup disable flows end-to-end', async () => {
    const user = userEvent.setup();
    await showWindow();
    mountBackups('prod-eu');

    await screen.findByText('daily at 03:00');

    // Edit setting (`keep-daily` -> 14)
    await user.click(screen.getByRole('button', { name: 'Edit setting' }));
    let dialog = await screen.findByRole('dialog');
    await user.click(within(dialog).getByRole('button', { name: 'keep-daily' }));
    const valInput = within(dialog).getByLabelText(/Value for keep-daily/i);
    await user.clear(valInput);
    await user.type(valInput, '14');
    await user.click(within(dialog).getByRole('button', { name: 'Review plan' }));
    await clickConfirmButton(user, 'Apply setting');
    expect(await screen.findByText('Updated keep-daily')).toBeDefined();
    expect(await screen.findByText('14d / 4w / 6m')).toBeDefined();

    // Trigger manual scheduled run
    await user.click(screen.getByRole('button', { name: 'Run scheduled backup' }));
    dialog = await screen.findByRole('dialog');
    await user.click(within(dialog).getByRole('button', { name: 'Review plan' }));
    await clickConfirmButton(user, 'Start backup job');
    expect(await screen.findByText(/Manual backup job apprafter-backup-manual-/)).toBeDefined();

    // Disable scheduled backups
    await user.click(screen.getByRole('button', { name: 'Disable schedule' }));
    dialog = await screen.findByRole('dialog');
    await user.click(within(dialog).getByRole('button', { name: 'Review plan' }));
    await clickConfirmButton(user, 'Disable backups');
    expect(await screen.findByText('Scheduled backups disabled')).toBeDefined();
  });

  test('lists snapshots, inspects via row click, creates on-demand snapshot, and exports bundle', async () => {
    const user = userEvent.setup();
    await showWindow();
    mountBackups('prod-eu');

    await screen.findByText('daily at 03:00');
    await user.click(screen.getByRole('tab', { name: /Snapshots/i }));

    expect(await screen.findByText('9f8e7d6c')).toBeDefined();
    expect(screen.queryByText('5a493827') === null).toBe(true);

    // Include other-cluster snapshots
    await user.click(screen.getByLabelText('All clusters'));
    await user.click(screen.getByRole('button', { name: 'Load snapshots' }));
    expect(await screen.findByText('5a493827')).toBeDefined();

    // Row click inspects manifest details via op_start_backup_show
    await user.click(screen.getByText('9f8e7d6c'));
    let dialog = await screen.findByRole('dialog');
    expect(await within(dialog).findByText(/Application · web\/landing/)).toBeDefined();
    await user.click(within(dialog).getByText('Close'));

    // Create on-demand snapshot
    await user.click(screen.getByRole('button', { name: 'Create snapshot' }));
    dialog = await screen.findByRole('dialog');
    await user.click(within(dialog).getByRole('button', { name: 'Review plan' }));
    await clickConfirmButton(user, 'Create snapshot');
    expect(await screen.findByText('On-demand snapshot created')).toBeDefined();

    // Export unencrypted bundle
    await user.click(screen.getByRole('button', { name: 'Export plaintext' }));
    dialog = await screen.findByRole('dialog');
    await user.type(within(dialog).getByLabelText(/Output directory/i), '/tmp/prod-export');
    await user.click(within(dialog).getByRole('button', { name: 'Review plan' }));
    await clickConfirmButton(user, 'Export files');
    expect(await screen.findByText('Unencrypted export complete')).toBeDefined();
  });

  test('executes check, unlock, destructive prune, and destructive restore with typed confirmation', async () => {
    const user = userEvent.setup();
    await showWindow();
    mountBackups('prod-eu');

    await screen.findByText('daily at 03:00');
    await user.click(screen.getByRole('tab', { name: /Maintenance & Restore/i }));

    // Check
    await user.click(screen.getByRole('button', { name: 'Verify repository' }));
    let dialog = await screen.findByRole('dialog');
    await user.click(within(dialog).getByRole('button', { name: 'Review plan' }));
    await clickConfirmButton(user, 'Run check');
    expect(await screen.findByText('Repository index check passed')).toBeDefined();

    // Unlock
    await user.click(screen.getByRole('button', { name: 'Remove stale locks' }));
    dialog = await screen.findByRole('dialog');
    await user.click(within(dialog).getByRole('button', { name: 'Review plan' }));
    await clickConfirmButton(user, 'Unlock repository');
    expect(await screen.findByText('Stale locks removed')).toBeDefined();

    // Destructive Prune
    await user.click(screen.getByRole('button', { name: 'Prune snapshots' }));
    dialog = await screen.findByRole('dialog');
    await user.click(within(dialog).getByRole('button', { name: 'Review prune plan' }));
    await clickConfirmButton(user, 'Prune snapshots');
    expect(await screen.findByText(/Pruned \d+ old run/)).toBeDefined();

    // Destructive Restore requires exact target name confirmation
    await user.click(screen.getByRole('button', { name: 'Restore from backup' }));
    dialog = await screen.findByRole('dialog');
    const reviewBtn = within(dialog).getByRole('button', {
      name: 'Review restore plan',
    }) as HTMLButtonElement;
    expect(reviewBtn.disabled).toBe(true);

    await user.type(within(dialog).getByLabelText(/Confirm target name/i), 'prod-eu');
    await waitFor(() => {
      expect(
        (within(dialog).getByRole('button', { name: 'Review restore plan' }) as HTMLButtonElement)
          .disabled,
      ).toBe(false);
    });
    await user.click(within(dialog).getByRole('button', { name: 'Review restore plan' }));
    await clickConfirmButton(user, 'Restore cluster');
    expect(await screen.findByText('Cluster restore completed')).toBeDefined();
  });

  test('provides valid modal presets, snapshots credentials & restore selector, export copy, and maintenance source bar', async () => {
    const user = userEvent.setup();
    await showWindow();
    mountBackups('prod-eu');
    await screen.findByText('daily at 03:00');

    // Overview displays staging size limit
    expect(screen.getByText('Staging size limit')).toBeDefined();
    expect(screen.getByText('10Gi')).toBeDefined();

    // Edit setting: prefilled current value + valid options (`cluster`, `monolithic`/`sequential`, no `parallel`)
    await user.click(screen.getByRole('button', { name: 'Edit setting' }));
    let dialog = await screen.findByRole('dialog');
    await user.click(within(dialog).getByRole('button', { name: 'keep-daily' }));
    expect((within(dialog).getByLabelText(/Value for keep-daily/i) as HTMLInputElement).value).toBe(
      '7',
    );
    await user.click(within(dialog).getByRole('button', { name: 'staging-mode' }));
    expect(within(dialog).getByRole('button', { name: 'monolithic' })).toBeDefined();
    expect(within(dialog).getByRole('button', { name: 'sequential' })).toBeDefined();
    expect(within(dialog).queryByRole('button', { name: 'parallel' })).toBeNull();
    await user.click(within(dialog).getByRole('button', { name: 'staging-size-limit' }));
    const limitInput = within(dialog).getByLabelText(
      /Value for staging-size-limit/i,
    ) as HTMLInputElement;
    expect(limitInput.value).toBe('10Gi');
    await user.click(within(dialog).getByRole('button', { name: 'enforce' }));
    expect(within(dialog).getByRole('button', { name: 'cluster' })).toBeDefined();
    await user.click(within(dialog).getByRole('button', { name: 'Cancel' }));

    // Reconfigure modal: Credential Secret placeholder + Enforce/Staging segmented buttons
    await user.click(screen.getByRole('button', { name: 'Reconfigure' }));
    dialog = await screen.findByRole('dialog');
    expect(
      (within(dialog).getByLabelText('Credential Secret name') as HTMLInputElement).placeholder,
    ).toBe('apprafter-backup-s3');
    expect(
      within(within(dialog).getByRole('group', { name: 'Enforce mode' })).getByRole('button', {
        name: 'cluster',
      }),
    ).toBeDefined();
    await user.click(within(dialog).getByRole('button', { name: 'Cancel' }));

    // Snapshots tab: credentials editor toggles & Export modal shows accurate copy
    await user.click(screen.getByRole('tab', { name: /Snapshots/i }));
    await screen.findByText('9f8e7d6c');
    expect(screen.queryByLabelText('Restic passphrase')).toBeNull();
    await user.click(screen.getByRole('button', { name: 'Credentials' }));
    expect(screen.getByLabelText('Restic passphrase')).toBeDefined();

    await user.click(screen.getByRole('button', { name: 'Export plaintext' }));
    dialog = await screen.findByRole('dialog');
    expect(within(dialog).getByText(/no Kubernetes CRs and no Secrets/i)).toBeDefined();
    expect(within(dialog).queryByText(/decrypted Secrets/i)).toBeNull();
    await user.click(within(dialog).getByRole('button', { name: 'Cancel' }));

    // Maintenance tab: shared Repository source selector + Restore loaded snapshot picker
    await user.click(screen.getByRole('tab', { name: /Maintenance & Restore/i }));
    expect(screen.getByRole('button', { name: 'Local backups' })).toBeDefined();
    await user.click(screen.getByRole('button', { name: 'Restore from backup' }));
    dialog = await screen.findByRole('dialog');
    const picker = within(dialog).getByLabelText('Choose loaded snapshot') as HTMLSelectElement;
    expect(picker.options.length).toBeGreaterThanOrEqual(2);
    await user.click(within(dialog).getByRole('button', { name: 'Cancel' }));
  });

  test('supports Maintenance restore --reprovision with machine catalogue SKU and cross-target destination', async () => {
    const user = userEvent.setup();
    await showWindow();
    mountBackups('prod-eu');
    await screen.findByText('daily at 03:00');

    await user.click(screen.getByRole('tab', { name: /Maintenance & Restore/i }));
    await user.click(screen.getByRole('button', { name: 'Restore from backup' }));
    const dialog = await screen.findByRole('dialog');
    const destSelect = within(dialog).getByLabelText(
      'Destination target (--target)',
    ) as HTMLSelectElement;
    expect(destSelect.value).toBe('prod-eu');
    await user.click(
      within(dialog).getByRole('button', { name: 'Reprovision fresh cluster (--reprovision)' }),
    );
    await user.click(
      within(dialog).getByRole('button', { name: 'Choose from machine catalogue…' }),
    );
    await user.click(await within(dialog).findByText('cx22'));
    expect(
      (
        within(dialog).getByLabelText(
          'Hetzner server type (--server-type, optional)',
        ) as HTMLInputElement
      ).value,
    ).toBe('cx22');
    await user.type(within(dialog).getByLabelText('Confirm target name ("prod-eu")'), 'prod-eu');
    await user.click(within(dialog).getByRole('button', { name: 'Review restore plan' }));
    const confirm = await screen.findByRole('dialog', { name: /Reprovision & restore/i });
    expect(confirm.textContent).toContain('ClusterReprovision');
    await user.click(within(confirm).getByRole('button', { name: 'Restore cluster' }));
    expect(await screen.findByText('Cluster restore completed')).toBeDefined();
  });
});
