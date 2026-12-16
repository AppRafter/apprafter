// SPDX-License-Identifier: FSL-1.1-Apache-2.0
import { afterEach, beforeEach, describe, expect, mock, test } from 'bun:test';
import { QueryClientProvider } from '@tanstack/react-query';
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks';
import { cleanup, render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { ToastProvider, ToastViewport } from '../components/Toast';
import type { UpdateCheck } from '../ipc/generated/UpdateCheck';
import type { UpdateInstallResult } from '../ipc/generated/UpdateInstallResult';
import { PlatformContext } from '../state/platform';
import { createQueryClient } from '../state/queryClient';
import { appInfo, settings } from '../test/fixtures';
import { toolchainReport, whoamiReport } from '../test/flows';
import { settleIpc } from '../test/settle';
import { LINKS } from './links';
import { SettingsDialog } from './SettingsDialog';

let calls: { cmd: string; args: Record<string, unknown> }[];
let checkResult: UpdateCheck | Error;
let installResult: UpdateInstallResult;

async function openDialog() {
  render(
    <QueryClientProvider client={createQueryClient()}>
      <PlatformContext value={appInfo()}>
        <ToastProvider>
          <SettingsDialog onClose={mock()} onSecurity={mock()} />
          <ToastViewport />
        </ToastProvider>
      </PlatformContext>
    </QueryClientProvider>,
  );
  await screen.findByRole('radiogroup', { name: 'Theme' });
  return userEvent.setup();
}

describe('SettingsDialog Updates row', () => {
  beforeEach(() => {
    calls = [];
    checkResult = {
      currentVersion: '0.1.0',
      available: false,
      latestVersion: null,
      publishedAt: null,
      notes: null,
      canAutoInstall: true,
      message: 'You are running the latest version.',
    };
    installResult = {
      installedVersion: '0.1.1',
      relaunching: true,
    };
    mockIPC((cmd, args) => {
      calls.push({ cmd, args: (args ?? {}) as Record<string, unknown> });
      if (cmd === 'settings_get') return settings();
      if (cmd === 'whoami') return whoamiReport({ status: 'skipped', reason: 'no_ping' });
      if (cmd === 'toolchain_status') return toolchainReport();
      if (cmd === 'update_check') {
        if (checkResult instanceof Error) {
          return Promise.reject({
            code: null,
            message: checkResult.message,
            help: null,
            causes: [],
            fields: {},
          });
        }
        return checkResult;
      }
      if (cmd === 'update_install') return installResult;
      return null;
    });
  });

  afterEach(async () => {
    cleanup();
    await settleIpc();
    clearMocks();
  });

  test('shows up-to-date message when update_check reports no newer version', async () => {
    const user = await openDialog();
    await user.click(screen.getByRole('button', { name: 'Check for updates' }));
    await screen.findByText('You are running the latest version.');
    expect(screen.getByRole('button', { name: 'Check again' })).toBeDefined();
    expect(calls.some((c) => c.cmd === 'update_check')).toBe(true);
  });

  test('installs and restarts when an auto-installable update is available', async () => {
    checkResult = {
      currentVersion: '0.1.0',
      available: true,
      latestVersion: '0.1.1',
      publishedAt: '2026-12-17T00:00:00Z',
      notes: 'Fixes',
      canAutoInstall: true,
      message: null,
    };
    const user = await openDialog();
    await user.click(screen.getByRole('button', { name: 'Check for updates' }));
    const installButton = await screen.findByRole('button', { name: 'Install & restart' });
    await user.click(installButton);
    await screen.findByText('Updated to 0.1.1. Restarting…');
    const installCall = calls.find((c) => c.cmd === 'update_install');
    expect(installCall).toEqual({
      cmd: 'update_install',
      args: {
        args: {
          expectedVersion: '0.1.1',
          relaunch: true,
        },
      },
    });
  });

  test('offers manual download page without auto-install button on .deb/.rpm installs', async () => {
    checkResult = {
      currentVersion: '0.1.0',
      available: true,
      latestVersion: '0.1.1',
      publishedAt: null,
      notes: null,
      canAutoInstall: false,
      message: 'Download the latest .deb or .rpm package from apprafter.dev/download.',
    };
    const user = await openDialog();
    await user.click(screen.getByRole('button', { name: 'Check for updates' }));
    const openDownload = await screen.findByRole('button', { name: 'Open download page' });
    expect(screen.queryByRole('button', { name: 'Install & restart' })).toBeNull();
    await user.click(openDownload);
    const openerCall = calls.find((c) => c.cmd === 'plugin:opener|open_url');
    expect(openerCall?.args.url).toBe(LINKS.download);
  });

  test('displays safe error message and retry action when update_check fails', async () => {
    checkResult = new Error('Could not reach the update feed.');
    const user = await openDialog();
    await user.click(screen.getByRole('button', { name: 'Check for updates' }));
    await screen.findByText('Could not reach the update feed.');
    expect(screen.getByRole('button', { name: 'Retry' })).toBeDefined();
    expect(screen.getByRole('button', { name: 'Download page' })).toBeDefined();
  });
});
