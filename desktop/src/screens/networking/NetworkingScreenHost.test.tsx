// SPDX-License-Identifier: FSL-1.1-Apache-2.0
import { afterEach, beforeEach, describe, expect, test } from 'bun:test';
import { emit } from '@tauri-apps/api/event';
import { clearMocks } from '@tauri-apps/api/mocks';
import { act, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import * as api from '../../ipc/api';
import { uiErrorOf } from '../../ipc/api';
import type { DomainAddForm } from '../../ipc/generated/DomainAddForm';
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
import { NetworkingScreenHost } from './NetworkingScreenHost';

let stopVisibility: (() => void) | null = null;

function mountNetworking(target = 'prod-eu'): void {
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
    <NetworkingScreenHost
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

describe('NetworkingScreenHost (D.9 / WI-1200)', () => {
  test('renders public IP, origin firewall, egress profile, domains, and certificates for prod-eu', async () => {
    await showWindow();
    mountNetworking('prod-eu');

    expect(await screen.findByText('203.0.113.42')).toBeDefined();
    expect(screen.getByText('2001:db8:42::1')).toBeDefined();
    const domainsRegion = await screen.findByRole('region', { name: 'Registered domains' });
    const domainPrimary = within(domainsRegion).getByText('apps.example.com');
    expect(domainPrimary.classList.contains('net-domain-primary')).toBe(true);
    expect(within(domainsRegion).getByText('*.apps.example.com')).toBeDefined();
    const certInDomain = within(domainsRegion).getByText('origin-tls');
    expect(certInDomain.getAttribute('title')).toBe('origin-tls');
    const domainRow = domainPrimary.closest('tr');
    expect(domainRow?.textContent).not.toContain('2026-10-01T12:00:00Z');
    const addedCell = within(domainsRegion).getByText('by alice').closest('td');
    expect(addedCell?.getAttribute('title')).toContain('UTC: 2026-10-01T12:00:00Z');
    expect(addedCell?.getAttribute('title')).toContain('by alice');

    const certsRegion = screen.getByRole('region', { name: 'Imported certificates' });
    const certSecret = within(certsRegion).getByText('origin-tls');
    expect(certSecret.getAttribute('title')).toBe('origin-tls');
    const certRow = certSecret.closest('tr');
    const sanItems = certRow?.querySelectorAll('.net-san-item') ?? [];
    expect(sanItems.length).toBe(4);
    expect(sanItems[0]?.getAttribute('title')).toBe('example.com');
    expect(sanItems[3]?.getAttribute('title')).toBe('*.apps.example.com');

    expect(screen.getAllByText('origin-tls').length).toBeGreaterThan(0);
    expect(screen.getByText('Open 80 / 443')).toBeDefined();
  });

  test('renders unprovisioned IP, missing cert warning, drift callout, and Git-managed egress on staging', async () => {
    await showWindow();
    mountNetworking('staging');

    expect(await screen.findByText('Server has not been provisioned yet.')).toBeDefined();
    const domainsRegion = await screen.findByRole('region', { name: 'Registered domains' });
    expect(within(domainsRegion).getByText('stage.example.com')).toBeDefined();
    expect(screen.getByText('Missing referenced TLS certificates')).toBeDefined();
    expect(screen.getByText('Local vs cluster drift')).toBeDefined();
    expect(screen.getByText('Git-managed in Argo CD')).toBeDefined();
  });

  test('imports TLS cert without leaking private key bytes in review DOM, then adds & removes domain', async () => {
    await showWindow();
    const user = userEvent.setup();
    mountNetworking('prod-eu');
    const domainsRegion = await screen.findByRole('region', { name: 'Registered domains' });
    expect(within(domainsRegion).getByText('apps.example.com')).toBeDefined();

    // 1. Import TLS cert (keyPem MUST NOT appear in review modal DOM).
    const secretKeySentinel = 'PRIVATE-KEY-SENTINEL-DO-NOT-ECHO';
    await user.click(screen.getByRole('button', { name: 'Import certificate' }));
    const dialog = screen.getByRole('dialog');
    await user.type(within(dialog).getByLabelText('Secret name'), 'edge-tls');
    await user.type(
      within(dialog).getByLabelText('Certificate PEM'),
      '-----BEGIN CERTIFICATE-----\nCERTBODY\n-----END CERTIFICATE-----',
    );
    await user.type(
      within(dialog).getByLabelText('Private key PEM'),
      `-----BEGIN PRIVATE KEY-----\n${secretKeySentinel}\n-----END PRIVATE KEY-----`,
    );
    await user.click(within(dialog).getByRole('button', { name: 'Review import' }));

    await within(await screen.findByRole('dialog')).findByText(/Import certificate · edge-tls/);
    const confirmCertDlg = screen.getByRole('dialog');
    expect(confirmCertDlg.textContent).not.toContain(secretKeySentinel);
    await user.click(within(confirmCertDlg).getByRole('button', { name: 'Import certificate' }));

    await waitFor(() => {
      const certsRegion = screen.getByRole('region', { name: 'Imported certificates' });
      expect(within(certsRegion).getByText('edge-tls')).toBeDefined();
    });

    // 2. Register new domain referencing origin-tls.
    await user.click(screen.getByRole('button', { name: 'Add domain' }));
    const addDlg = screen.getByRole('dialog');
    await user.type(within(addDlg).getByLabelText('Apex domain'), 'shop.example.com');
    await user.click(within(addDlg).getByRole('button', { name: 'Review domain' }));
    const confirmAddDlg = await screen.findByRole('dialog');
    await user.click(await within(confirmAddDlg).findByRole('button', { name: 'Add domain' }));

    await waitFor(() => {
      expect(within(domainsRegion).getByText('shop.example.com')).toBeDefined();
    });

    // 3. Remove domain that is still referenced -> blocked -> opt-in force -> execute.
    const row = within(domainsRegion).getByText('apps.example.com').closest('tr');
    if (row === null) throw new Error('expected domain row');
    await user.click(within(row).getByRole('button', { name: 'Remove' }));
    expect(await screen.findByText('Domain removal blocked')).toBeDefined();
    await user.click(screen.getByLabelText(/Force remove this domain/));
    await user.click(screen.getByRole('button', { name: 'Review forced removal' }));
    const removeConfirmBtn = await screen.findByRole('button', { name: 'Remove domain' });
    await user.click(removeConfirmBtn);

    await waitFor(() => {
      expect(within(domainsRegion).queryByText('apps.example.com') === null).toBe(true);
    });
  });

  test('toggles origin firewall and switches egress profile through review confirmation', async () => {
    await showWindow();
    const user = userEvent.setup();
    mountNetworking('prod-eu');
    await screen.findByText('Open 80 / 443');

    await user.click(screen.getByRole('button', { name: 'Restrict to Cloudflare' }));
    await waitFor(() => {
      const dlg = screen.getByRole('dialog');
      expect(within(dlg).queryByRole('button', { name: 'Restrict to Cloudflare' }) !== null).toBe(
        true,
      );
    });
    await user.click(
      within(screen.getByRole('dialog')).getByRole('button', { name: 'Restrict to Cloudflare' }),
    );
    await waitFor(() => {
      expect(screen.getByText('Cloudflare only')).toBeDefined();
    });

    await user.click(screen.getByRole('button', { name: 'strict' }));
    await waitFor(() => {
      const dlg = screen.getByRole('dialog');
      expect(within(dlg).queryByRole('button', { name: 'Set egress to strict' }) !== null).toBe(
        true,
      );
    });
    await user.click(
      within(screen.getByRole('dialog')).getByRole('button', { name: 'Set egress to strict' }),
    );
    await waitFor(() => {
      expect(screen.getByRole('button', { name: 'strict' }).hasAttribute('disabled')).toBe(true);
    });
  });

  test('AddDomainModal passes optional addedBy (--added-by) when entered', async () => {
    const user = userEvent.setup();
    const calls: DomainAddForm[] = [];
    const { AddDomainModal } = await import('./NetworkingModals');
    renderScreen(
      <AddDomainModal
        target="prod-eu"
        certs={[]}
        prepare={async (form) => {
          calls.push(form);
          return api.opStartDomainAddPrepare(form);
        }}
        onDone={() => undefined}
        onClose={() => undefined}
      />,
    );
    await user.type(screen.getByLabelText('Apex domain'), 'shop.example.com');
    await user.type(screen.getByLabelText('Imported TLS certificate name'), 'origin-tls');
    await user.type(screen.getByLabelText('Added by (optional, --added-by)'), 'ci-bot');
    await user.click(screen.getByRole('button', { name: 'Review domain' }));
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(calls[0]).toEqual({
      target: 'prod-eu',
      domain: 'shop.example.com',
      cert: 'origin-tls',
      addedBy: 'ci-bot',
    });
  });

  test('renders Re-apply current policy action when origin firewall has drifted', async () => {
    const user = userEvent.setup();
    mountNetworking('staging');
    await act(async () => {
      await emit(WINDOW_VISIBILITY, { visible: true, minimized: null } satisfies WindowVisibility);
    });
    const btn = await screen.findByRole('button', { name: 'Re-apply current policy' });
    await user.click(btn);
    const dlg = await screen.findByRole('dialog');
    expect(dlg).toBeDefined();
  });
});
