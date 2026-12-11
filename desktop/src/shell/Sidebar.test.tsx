// SPDX-License-Identifier: FSL-1.1-Apache-2.0
import { afterEach, beforeEach, describe, expect, mock, test } from 'bun:test';
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks';
import { act, cleanup, screen, within } from '@testing-library/react';
import type { AppInfo } from '../ipc/generated/AppInfo';
import type { OpSummary } from '../ipc/generated/OpSummary';
import { refreshList, resetOperations } from '../ipc/operations';
import type { TargetTab } from '../state/session';
import { renderScreen } from '../test/screens';
import { settleIpc } from '../test/settle';
import { Sidebar, type SidebarProps } from './Sidebar';

const INFO: AppInfo = {
  os: 'linux',
  desktopVersion: '0.1.0',
  coreVersion: '0.2.80',
  secrets: {
    mode: 'files',
    slots: [],
    protected: false,
    store: '~/.config/apprafter',
    problem: null,
    helloHere: false,
    onlyRecoveryHere: false,
    rotationRunning: false,
  },
  account: 'alex',
  host: 'workstation',
  auth: {
    available: true,
    method: 'polkit',
    unavailable: null,
    biometricsChoice: false,
    passwordField: false,
  },
  sessionEvents: { lock: true, sleep: true },
  testBuild: false,
  settingsNotice: null,
};

const TAB: TargetTab = { key: 'a', target: 'prod-eu', section: 'apps' };

let calls: { cmd: string; args: unknown }[];
let summaries: OpSummary[];

beforeEach(() => {
  calls = [];
  summaries = [];
  mockIPC((cmd, args) => {
    calls.push({ cmd, args });
    return cmd === 'op_list' ? summaries : null;
  });
});

// Unmount first: a reset publishes, and a mounted indicator would re-render outside act().
afterEach(async () => {
  cleanup();
  await settleIpc();
  resetOperations();
  clearMocks();
});

function sidebar(more: Partial<SidebarProps> = {}) {
  const props: SidebarProps = {
    os: 'linux',
    tab: TAB,
    info: INFO,
    onNavigate: mock(),
    onShowTargets: mock(),
    onLock: mock(),
    ...more,
  };
  const user = renderScreen(<Sidebar {...props} />, { info: props.info });
  return { user, ...props };
}

describe('Sidebar', () => {
  test('a target tab shows its name and both navs; the current section is marked', () => {
    sidebar();
    expect(screen.getByText('prod-eu')).toBeDefined();
    const current = screen.getByRole('button', { name: 'Applications' });
    expect(current.getAttribute('aria-current')).toBe('page');
    expect(screen.getByRole('button', { name: 'Overview' }).hasAttribute('aria-current')).toBe(
      false,
    );
    expect(screen.getByRole('button', { name: 'Target' })).toBeDefined();
  });

  test('on a target tab the cluster header has Run doctor; it opens Doctor · prod-eu', async () => {
    clearMocks(); // a doctor read that keeps running
    mockIPC((cmd) => {
      if (cmd === 'op_start_doctor') return 5_000_005;
      if (cmd === 'op_subscribe') return { subscription: 1, replay: [] };
      return cmd === 'op_list' ? [] : null;
    });
    const { user } = sidebar();
    const header = document.querySelector('.cluster-header') as HTMLElement;
    await user.click(within(header).getByRole('button', { name: 'Run doctor' }));
    expect(await screen.findByRole('dialog', { name: 'Doctor · prod-eu' })).toBeDefined();
  });

  test('the Targets view has no Run doctor', () => {
    sidebar({ tab: null });
    expect(screen.queryByRole('button', { name: 'Run doctor' })).toBeNull();
  });

  test('a nav item navigates', async () => {
    const { user, onNavigate } = sidebar();
    await user.click(screen.getByRole('button', { name: 'Backups' }));
    expect(onNavigate).toHaveBeenCalledWith('backups');
  });

  test('on the Targets view only the footer renders', () => {
    sidebar({ tab: null });
    expect(screen.queryByRole('button', { name: 'Overview' })).toBeNull();
    expect(screen.getByRole('button', { name: /Targets/ })).toBeDefined();
  });

  test('the footer: Targets, Security, Settings and Lock — the shortcuts per OS, Security without one', async () => {
    const onSettings = mock();
    const onSecurity = mock();
    const { user, onShowTargets, onLock } = sidebar({ os: 'macos', onSettings, onSecurity });
    const footer = document.querySelector('.sidebar-footer') as HTMLElement;
    expect(
      within(footer)
        .getAllByRole('button')
        .slice(0, 4)
        .map((button) => button.textContent),
    ).toEqual(['Targets ⌘T', 'Security', 'Settings ⌘,', 'Lock ⌘L']);
    const security = screen.getByRole('button', { name: 'Security' });
    expect(security.hasAttribute('aria-keyshortcuts')).toBe(false);
    await user.click(screen.getByRole('button', { name: 'Targets ⌘T' }));
    await user.click(security);
    await user.click(screen.getByRole('button', { name: 'Lock ⌘L' }));
    await user.click(screen.getByRole('button', { name: 'Settings ⌘,' }));
    expect(onShowTargets).toHaveBeenCalledTimes(1);
    expect(onSecurity).toHaveBeenCalledTimes(1);
    expect(onLock).toHaveBeenCalledTimes(1);
    expect(onSettings).toHaveBeenCalledTimes(1);
  });

  test('no Security entry without a page to open', () => {
    sidebar();
    expect(screen.queryByRole('button', { name: 'Security' })).toBeNull();
  });

  test('the item of the view shown is marked current: Security on its page, Targets on its view', () => {
    const currentOf = () =>
      ['Security', /^Targets/].map((name) =>
        screen.getByRole('button', { name }).getAttribute('aria-current'),
      );
    sidebar({ tab: null, onSecurity: mock(), view: 'security' });
    expect(currentOf()).toEqual(['page', null]);
    cleanup();
    sidebar({ tab: null, onSecurity: mock(), view: 'targets' });
    expect(currentOf()).toEqual([null, 'page']);
    cleanup();
    // A tab's sidebar: neither.
    sidebar({ onSecurity: mock() });
    expect(currentOf()).toEqual([null, null]);
  });

  test('no Settings entry without a dialog to open', () => {
    sidebar();
    expect(screen.queryByRole('button', { name: /Settings/ })).toBeNull();
  });

  test('the links open in the browser through the opener; the version is the app info', async () => {
    const { user } = sidebar();
    await user.click(screen.getByRole('button', { name: 'GitHub' }));
    await user.click(screen.getByRole('button', { name: 'Website' }));
    await user.click(screen.getByRole('button', { name: 'Docs' }));
    expect(
      calls
        .filter((c) => c.cmd === 'plugin:opener|open_url')
        .map((c) => (c.args as { url: string }).url),
    ).toEqual([
      'https://github.com/AppRafter/apprafter',
      'https://apprafter.dev',
      'https://docs.apprafter.dev',
    ]);
    expect(screen.getByText('v0.1.0')).toBeDefined();
  });

  test('"N running" counts the running operations and opens a sheet that cancels them', async () => {
    summaries = [
      { opId: 1, title: 'Upgrade platform', target: 'prod-eu', state: 'running', startedAtMs: 2 },
      { opId: 2, title: 'Back up now', target: 'staging', state: 'running', startedAtMs: 1 },
      { opId: 3, title: 'Remove target', target: 'lab', state: 'finished', startedAtMs: 0 },
    ];
    const { user } = sidebar();
    expect(screen.queryByRole('button', { name: /running/ })).toBeNull();
    await act(() => refreshList());
    await user.click(screen.getByRole('button', { name: '2 running' }));
    const sheet = screen.getByRole('dialog', { name: 'Running operations' });
    expect(within(sheet).getByText('Upgrade platform')).toBeDefined();
    expect(within(sheet).queryByText('Remove target')).toBeNull();
    await user.click(within(sheet).getByRole('button', { name: 'Cancel Back up now' }));
    expect(calls.filter((c) => c.cmd === 'op_cancel').map((c) => c.args)).toEqual([{ opId: 2 }]);
  });
});
