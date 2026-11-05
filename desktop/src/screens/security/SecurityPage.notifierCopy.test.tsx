// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// WI-826: the Security page's notification-privacy paragraph, on the real page over the mock
// IPC, the copy helpers unmocked. The paragraph stands directly under the limits' title and
// before whatever lock_info brings: it is there while the page is shown in every store state,
// and when lock_info refuses; the surrounding limits and error UI keep their places. Fixtures
// and hosts as SecurityPage.test.tsx has them; no flow runs, no plan, no real store.
import { afterEach, describe, expect, test } from 'bun:test';
import { QueryClientProvider } from '@tanstack/react-query';
import { clearMocks } from '@tauri-apps/api/mocks';
import { cleanup, render, screen, within } from '@testing-library/react';
import { ToastProvider, ToastViewport } from '../../components/Toast';
import * as api from '../../ipc/api';
import type { SecretsMode } from '../../ipc/generated/SecretsMode';
import type { UiError } from '../../ipc/generated/UiError';
import { installMockIpc } from '../../ipc/mock';
import { MOCK_STORE_PASSWORD } from '../../ipc/mock/lock';
import { PlatformGate } from '../../shell/PlatformGate';
import { LIMITS_TITLE } from '../../state/lockText';
import { NOTIFICATION_PRIVACY } from '../../state/notifierCopy';
import { createQueryClient } from '../../state/queryClient';
import { appInfo, STORE_PROBLEMS } from '../../test/fixtures';
import { renderScreen, ScreenHost } from '../../test/screens';
import { settleIpc } from '../../test/settle';
import { SecurityPage } from './SecurityPage';

afterEach(async () => {
  cleanup();
  await settleIpc();
  clearMocks();
});

type Invoke = (cmd: string, args?: unknown, options?: unknown) => unknown;
const internals = () =>
  (window as unknown as { __TAURI_INTERNALS__: { invoke: Invoke } }).__TAURI_INTERNALS__;

/** `cmd` refused with `error` from now on (a spy over the mock's invoke). */
function refuse(cmd: string, error: UiError): void {
  const at = internals();
  const invoke = at.invoke;
  at.invoke = (c, args, options) => (c === cmd ? Promise.reject(error) : invoke(c, args, options));
}

/**
 * The page as the shell hosts it, unlocked on the mock with the store's `secrets`; `before` runs
 * on the unlocked mock just before the page renders. Returns the page's own view.
 */
async function open(secrets: SecretsMode = 'files', before: () => void = () => {}) {
  installMockIpc({ opDelayMs: 0, secrets });
  if (secrets === 'files') await api.unlock();
  else await api.unlockWithPassword(MOCK_STORE_PASSWORD);
  before();
  render(
    <QueryClientProvider client={createQueryClient()}>
      <PlatformGate>
        <ToastProvider>
          <ScreenHost>
            <SecurityPage />
          </ScreenHost>
          <ToastViewport />
        </ToastProvider>
      </PlatformGate>
    </QueryClientProvider>,
  );
  await screen.findByRole('heading', { level: 1, name: 'Security' });
  return screen
    .getByRole('heading', { level: 1, name: 'Security' })
    .closest('.view') as HTMLElement;
}

const view = () =>
  screen.getByRole('heading', { level: 1, name: 'Security' }).closest('.view') as HTMLElement;

describe('the Security page’s notification-privacy paragraph (WI-826)', () => {
  test('files: exactly once, directly under the limits title, before the limits', async () => {
    const page = await open('files');
    const said = within(page).getAllByText(NOTIFICATION_PRIVACY);
    expect(said).toHaveLength(1);
    const head = within(page).getByText(LIMITS_TITLE);
    expect(head.nextElementSibling === said[0]).toBe(true);
    // The dynamic branch still follows with the limits it answers.
    expect(await within(page).findByText(/Yama ptrace_scope is 0/)).toBeDefined();
  });

  test.each(['locked', 'locking', 'unlocking', 'rotating'] as const)(
    '%s: the paragraph is there with the store protected or mid-change',
    async (secrets) => {
      const page = await open(secrets);
      expect(within(page).getAllByText(NOTIFICATION_PRIVACY)).toHaveLength(1);
    },
  );

  test('lock_info refuses: the paragraph stands, and the error keeps its place', async () => {
    const error: UiError = {
      code: 'apprafter::io',
      message: 'the lock state cannot be read',
      help: null,
      causes: [],
      fields: {},
    };
    const page = await open('files', () => refuse('lock_info', error));
    expect(within(page).getAllByText(NOTIFICATION_PRIVACY)).toHaveLength(1);
    expect(await within(page).findByText(error.message)).toBeDefined();
    expect(within(page).queryByText(/Yama ptrace_scope/)).toBeNull();
  });

  test.each(STORE_PROBLEMS)(
    'a store whose lock state cannot be used (%s): the paragraph stands beside the problem',
    async (_state, problemSecrets) => {
      installMockIpc({ opDelayMs: 0 });
      await api.unlock();
      renderScreen(<SecurityPage />, { info: appInfo({ secrets: problemSecrets }) });
      await screen.findByRole('heading', { level: 1, name: 'Security' });
      expect(within(view()).getAllByText(NOTIFICATION_PRIVACY)).toHaveLength(1);
      expect(screen.getByText(problemSecrets.problem?.message ?? '?')).toBeDefined();
    },
  );
});
