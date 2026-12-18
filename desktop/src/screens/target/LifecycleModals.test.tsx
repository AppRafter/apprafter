// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Unit and flow tests for D.12 lifecycle & access UI over mock IPC:
// ClusterLifecycleCard (including honest unavailable plan/upgrade-tier rows),
// ClusterAccessCard (kubeconfig/argocd-password concealed copy, LostAgeKey replace, tunnel stop),
// LifecycleModals (up, apply, cluster-bootstrap, import, destroy with typed target confirmation),
// NodePrepModal, and ThisComputerRow login unavailable indicator.
import { afterEach, beforeEach, describe, expect, mock, test } from 'bun:test';
import { QueryClientProvider } from '@tanstack/react-query';
import { clearMocks } from '@tauri-apps/api/mocks';
import { act, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { ToastProvider } from '../../components/Toast';
import * as api from '../../ipc/api';
import { resetEndedAway } from '../../ipc/away';
import { resetLifecycle } from '../../ipc/lifecycle';
import { installMockIpc, mockOps } from '../../ipc/mock';
import { resetOperations } from '../../ipc/operations';
import { ThisComputerRow } from '../../shell/ThisComputer';
import { PlatformContext } from '../../state/platform';
import { createQueryClient } from '../../state/queryClient';
import { ScopeContext } from '../../state/scope';
import { appInfo } from '../../test/fixtures';
import { renderScreen } from '../../test/screens';
import { settleIpc } from '../../test/settle';
import { NodePrepModal } from '../nodes/NodePrepModal';
import { LifecycleModalHost } from './LifecycleModals';
import { TargetScreen } from './TargetScreen';

beforeEach(async () => {
  installMockIpc({ opDelayMs: 0 });
  await api.unlock();
});

afterEach(async () => {
  await settleIpc();
  resetOperations();
  resetEndedAway();
  resetLifecycle();
  clearMocks();
});

describe('D.12 lifecycle & access UI', () => {
  test('renders lifecycle cards, honest unavailable plan/upgrade-tier rows, and access actions', async () => {
    renderScreen(<TargetScreen name="prod-eu" onRenamed={() => {}} onRemoved={() => {}} />);

    expect(await screen.findByText('Cluster lifecycle')).toBeDefined();
    expect(screen.getByText('Cluster access')).toBeDefined();
    expect(screen.getByText('Plan infrastructure')).toBeDefined();
    expect(screen.getByText('Upgrade tier')).toBeDefined();
    expect(screen.getAllByText('Unavailable').length).toBeGreaterThanOrEqual(2);
    expect(screen.getByRole('button', { name: 'Destroy…' })).toBeDefined();
  });

  test('Apply reconciles unprovisioned target and transitions it to Provisioned', async () => {
    const user = renderScreen(
      <TargetScreen name="staging" onRenamed={() => {}} onRemoved={() => {}} />,
    );

    await user.click(await screen.findByRole('button', { name: 'Apply…' }));
    const form = await screen.findByRole('dialog', { name: 'Apply Hetzner infrastructure' });
    await user.click(within(form).getByRole('button', { name: 'Review plan' }));

    const confirm = await screen.findByRole('dialog', { name: 'Apply infrastructure · staging' });
    await user.click(within(confirm).getByRole('button', { name: 'Apply' }));

    expect(await screen.findByText(/Applied infrastructure for platform-1/)).toBeDefined();
    expect(await screen.findByText('Provisioned')).toBeDefined();
  });

  test('Up and Bootstrap cluster execute reviewed plans', async () => {
    const user = renderScreen(
      <TargetScreen name="staging" onRenamed={() => {}} onRemoved={() => {}} />,
    );

    await user.click(await screen.findByRole('button', { name: 'Up…' }));
    const upForm = await screen.findByRole('dialog', { name: 'Provision & bootstrap cluster' });
    await user.click(within(upForm).getByRole('button', { name: 'Review plan' }));
    const upConfirm = await screen.findByRole('dialog', {
      name: 'Provision & bootstrap staging',
    });
    await user.click(within(upConfirm).getByRole('button', { name: 'Run up' }));
    expect(await screen.findByText(/Cluster `platform-1` ready on tier 1/)).toBeDefined();

    await user.click(screen.getByRole('button', { name: 'Bootstrap cluster…' }));
    const bootForm = await screen.findByRole('dialog', { name: 'Bootstrap GitOps control plane' });
    await user.click(within(bootForm).getByRole('button', { name: 'Review plan' }));
    const bootConfirm = await screen.findByRole('dialog', {
      name: 'Bootstrap cluster · staging',
    });
    await user.click(within(bootConfirm).getByRole('button', { name: 'Bootstrap' }));
    expect(await screen.findByText(/Bootstrapped PlatformStack/)).toBeDefined();
  });

  test('Import detects existing state unless force is checked, then rebuilds state', async () => {
    const user = renderScreen(
      <TargetScreen name="prod-eu" onRenamed={() => {}} onRemoved={() => {}} />,
    );

    await user.click(await screen.findByRole('button', { name: 'Import state…' }));
    const form = await screen.findByRole('dialog', {
      name: 'Import cluster state from Hetzner Cloud',
    });
    await user.click(within(form).getByRole('button', { name: 'Scan resources' }));
    expect((await within(form).findByRole('alert')).textContent).toContain('Force overwrite');

    await user.click(
      within(form).getByLabelText('Force overwrite existing or unreadable state.json'),
    );
    await user.click(within(form).getByRole('button', { name: 'Scan resources' }));
    const confirm = await screen.findByRole('dialog', { name: 'Import state · prod-eu' });
    await user.click(within(confirm).getByRole('button', { name: 'Import state' }));
    expect(await screen.findByText(/Imported platform-1/)).toBeDefined();
  });

  test('Kubeconfig copy, LostAgeKey confirmation replace, Argo CD copy, and Clear clipboard work cleanly', async () => {
    const internals = (
      window as unknown as {
        __TAURI_INTERNALS__: { invoke: (cmd: string, args?: unknown) => Promise<unknown> };
      }
    ).__TAURI_INTERNALS__;
    const origInvoke = internals.invoke;
    let firstKube = true;
    internals.invoke = async (cmd, args) => {
      if (cmd === 'op_start_lifecycle_kubeconfig' && firstKube) {
        const a = (args as { args: { replaceLostKey: boolean } }).args;
        if (!a.replaceLostKey) {
          firstKube = false;
          return mockOps().startRead('Copy kubeconfig · prod-eu', 'prod-eu', {
            end: () => ({
              result: {
                outcome: 'lost_age_key',
                keyPath: '/tmp/test-age.key',
                affectedTargets: ['prod-eu', 'staging'],
              },
            }),
          });
        }
      }
      return origInvoke(cmd, args);
    };

    const user = renderScreen(
      <TargetScreen name="prod-eu" onRenamed={() => {}} onRemoved={() => {}} />,
    );
    await user.click(await screen.findByRole('button', { name: 'Copy kubeconfig' }));

    const lostDialog = await screen.findByRole('dialog', {
      name: 'Encrypted cache key is missing',
    });
    expect(lostDialog.textContent).toContain('/tmp/test-age.key');
    expect(lostDialog.textContent).toContain('prod-eu, staging');
    await user.click(
      within(lostDialog).getByRole('button', { name: 'Replace age key & re-fetch' }),
    );

    expect(
      (await screen.findAllByText(/Kubeconfig copied \(203\.0\.113\.10/)).length,
    ).toBeGreaterThanOrEqual(1);
    await user.click(screen.getByRole('button', { name: 'Copy Argo CD password' }));
    expect(
      (await screen.findAllByText(/Argo CD password for `admin` copied/)).length,
    ).toBeGreaterThanOrEqual(1);

    await user.click(screen.getByRole('button', { name: 'Clear clipboard' }));
    expect(await screen.findByText('Secret clipboard cleared.')).toBeDefined();
  });

  test('Open Argo CD starts loopback tunnel, shows URL, and stops cleanly', async () => {
    const user = renderScreen(
      <TargetScreen name="prod-eu" onRenamed={() => {}} onRemoved={() => {}} />,
    );

    await user.click(await screen.findByRole('button', { name: 'Open Argo CD…' }));
    const dialog = await screen.findByRole('dialog', { name: 'Open Argo CD tunnel' });
    await user.type(within(dialog).getByLabelText(/Local port/), '9443');
    await user.click(within(dialog).getByRole('button', { name: 'Start tunnel' }));

    expect(
      await screen.findByText('https://localhost:9443/applications?proj=apps,default'),
    ).toBeDefined();
    await user.click(screen.getByRole('button', { name: 'Stop tunnel' }));
    await waitFor(() => expect(screen.queryByRole('button', { name: 'Stop tunnel' })).toBeNull());
  });

  test('Destroy enforces target-name confirmation and clears provisioned state', async () => {
    const user = renderScreen(
      <TargetScreen name="prod-eu" onRenamed={() => {}} onRemoved={() => {}} />,
    );

    await user.click(await screen.findByRole('button', { name: 'Destroy…' }));
    const confirm = await screen.findByRole('dialog', {
      name: 'Destroy infrastructure for prod-eu?',
    });
    expect(confirm.textContent).toContain('Project-wide destructive teardown');
    const destroyBtn = within(confirm).getByRole('button', { name: 'Destroy all resources' });
    expect((destroyBtn as HTMLButtonElement).disabled).toBe(true);

    const typeField = within(confirm).getByRole('textbox');
    await user.type(typeField, 'prod-eu');
    expect((destroyBtn as HTMLButtonElement).disabled).toBe(false);
    await user.click(destroyBtn);

    expect(await screen.findByText(/Destroyed 3 Hetzner resources for prod-eu/)).toBeDefined();
    expect(await screen.findByText('Not provisioned')).toBeDefined();
  });

  test('NodePrepModal prepares and executes node prep plan cleanly', async () => {
    const user = userEvent.setup();
    let doneSummary = '';
    const scope = {
      gone: () => false,
      onGone: () => () => {},
    };
    render(
      <QueryClientProvider client={createQueryClient()}>
        <PlatformContext value={appInfo()}>
          <ScopeContext.Provider value={scope}>
            <ToastProvider>
              <NodePrepModal
                target="prod-eu"
                onDone={(summary) => {
                  doneSummary = summary;
                }}
                onFailed={() => {}}
                onClose={() => {}}
              />
            </ToastProvider>
          </ScopeContext.Provider>
        </PlatformContext>
      </QueryClientProvider>,
    );

    const confirm = await screen.findByRole('dialog', { name: 'Prepare node · prod-eu' });
    await act(async () => {
      await user.click(within(confirm).getByRole('button', { name: 'Prepare node' }));
    });
    await waitFor(() => expect(doneSummary).toContain('Prepared node 203.0.113.10'));
  });

  test('ThisComputerRow surfaces honest login unavailable note', async () => {
    render(
      <QueryClientProvider client={createQueryClient()}>
        <PlatformContext value={appInfo()}>
          <ThisComputerRow />
        </PlatformContext>
      </QueryClientProvider>,
    );
    expect(
      await screen.findByText(
        'Managed login (apprafter login) is not implemented yet in this self-hosted build.',
      ),
    ).toBeDefined();
  });

  test('OpenArgocdModal forwards custom project filter and builds matching local URL', async () => {
    const user = userEvent.setup();
    const { buildArgocdLocalUrl } = await import('./ClusterAccessCard');
    expect(buildArgocdLocalUrl(8080, false, 'platform')).toBe(
      'https://localhost:8080/applications?proj=platform',
    );
    expect(buildArgocdLocalUrl(8080, true, 'platform')).toBe('https://localhost:8080');

    let capturedProject: string | null = null;
    render(
      <QueryClientProvider client={createQueryClient()}>
        <PlatformContext value={appInfo()}>
          <LifecycleModalHost
            target="prod-eu"
            defaultServerType={null}
            modal={{ kind: 'open-argocd' }}
            onClose={mock()}
            onMutated={mock()}
            onFailed={mock()}
            onReplaceLostKey={mock()}
            onTunnelStarted={(_opId, _allProjects, _copied, project) => {
              capturedProject = project ?? null;
            }}
          />
        </PlatformContext>
      </QueryClientProvider>,
    );
    await user.click(screen.getByRole('button', { name: 'platform' }));
    await user.click(screen.getByRole('button', { name: 'Start tunnel' }));
    await waitFor(() => expect(capturedProject).toBe('platform'));
  });

  test('LifecycleApplyModal opens MachinePicker catalogue and fills server type SKU', async () => {
    const user = userEvent.setup();
    render(
      <QueryClientProvider client={createQueryClient()}>
        <PlatformContext value={appInfo()}>
          <LifecycleModalHost
            target="prod-eu"
            defaultServerType={null}
            modal={{ kind: 'apply' }}
            onClose={mock()}
            onMutated={mock()}
            onFailed={mock()}
            onReplaceLostKey={mock()}
            onTunnelStarted={mock()}
          />
        </PlatformContext>
      </QueryClientProvider>,
    );
    await user.click(screen.getByRole('button', { name: 'Choose from machine catalogue…' }));
    const skuBtn = await screen.findByText('cx22');
    await user.click(skuBtn);
    expect(
      (screen.getByLabelText('Hetzner server type (optional override)') as HTMLInputElement).value,
    ).toBe('cx22');
  });
});
