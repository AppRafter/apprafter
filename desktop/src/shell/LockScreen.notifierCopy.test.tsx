// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// WI-826: the lock footer's standing notification policy, on the real LockScreen over the IPC
// boundary (mockIPC), the copy helpers unmocked. The sentence follows only the reported secrets
// mode, beside the footer's own line, and only while the store's lock state is usable (problem
// null): a reported problem keeps the repair footer alone, which promises no notification
// checks. Nothing at the lock reads the notifier, the inbox, a pulse or a cluster, and cached
// cluster facts — names and counts — stay off the screen.
import { afterEach, beforeEach, describe, expect, test } from 'bun:test';
import { type QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks';
import { cleanup, render, screen } from '@testing-library/react';
import type { AppInfo } from '../ipc/generated/AppInfo';
import type { SecretsMode } from '../ipc/generated/SecretsMode';
import { lockFooter } from '../state/lockText';
import { notifierLockPolicyCopy } from '../state/notifierCopy';
import { PlatformContext } from '../state/platform';
import { createQueryClient } from '../state/queryClient';
import { TARGETS_KEY } from '../state/targets';
import {
  appInfo,
  lockState,
  STORE_NOT_PRIVATE,
  STORE_PROBLEMS,
  targetSummary,
} from '../test/fixtures';
import { settleIpc } from '../test/settle';
import { LockScreen } from './LockScreen';

let calls: string[];

beforeEach(() => {
  calls = [];
  mockIPC((cmd) => {
    calls.push(cmd);
    return null;
  });
});

afterEach(async () => {
  cleanup();
  await settleIpc();
  clearMocks();
});

const secrets = (mode: SecretsMode, problem: AppInfo['secrets']['problem'] = null) =>
  ({
    mode,
    slots: mode === 'locked' ? ['password', 'recovery_key'] : [],
    protected: mode === 'locked',
    store: '~/.config/apprafter',
    problem,
    helloHere: false,
    onlyRecoveryHere: false,
    rotationRunning: false,
  }) as AppInfo['secrets'];

function lockScreen(
  info: AppInfo = appInfo(),
  { client = createQueryClient() }: { client?: QueryClient } = {},
) {
  render(
    <QueryClientProvider client={client}>
      <PlatformContext value={info}>
        <LockScreen state={lockState()} />
      </PlatformContext>
    </QueryClientProvider>,
  );
}

/** Cached cluster facts, as a session that had unlocked leaves them: a lock must show none. */
function seedClusterFacts(client: QueryClient): void {
  client.setQueryData(TARGETS_KEY, {
    targets: [targetSummary({ name: 'prod-eu' }), targetSummary({ name: 'staging' })],
    unreadable: [],
    cliDefault: { status: 'set', name: 'prod-eu' },
  });
}

describe('the lock footer adds the store’s notification policy (WI-826)', () => {
  test.each(['files', 'locked', 'locking', 'unlocking', 'rotating'] as const)(
    '%s: the footer keeps its line and adds the policy sentence in the same footer',
    (mode) => {
      lockScreen(appInfo({ secrets: secrets(mode) }));
      expect(screen.getByText(lockFooter(mode, false))).toBeDefined();
      const policy = screen.getByText(notifierLockPolicyCopy(mode));
      expect(policy.closest('footer')?.className).toBe('lock-footer');
    },
  );

  // A reported problem is the unknown/unusable case: the repair footer owns the screen, and
  // nothing promises notification checks there (no mode is invented for it).
  test.each([...STORE_PROBLEMS, ...STORE_NOT_PRIVATE])(
    'a store with a reported problem (%s): the repair footer alone',
    (_state, problemSecrets) => {
      lockScreen(appInfo({ secrets: problemSecrets }));
      expect(screen.getByText(lockFooter(problemSecrets.mode, true))).toBeDefined();
      expect(screen.queryByText(/Notification checks/)).toBeNull();
    },
  );

  test('no cluster facts shown, and no notifier, inbox, pulse or cluster read at the lock', () => {
    const client = createQueryClient();
    seedClusterFacts(client);
    lockScreen(appInfo(), { client });
    expect(screen.getByText(notifierLockPolicyCopy('files'))).toBeDefined();
    const said = document.body.textContent ?? '';
    for (const fact of ['prod-eu', 'staging', 'Covers']) {
      expect(said.includes(fact)).toBe(false);
    }
    // The boundary stayed silent: the lock screen asked Rust for nothing at all.
    expect(calls).toEqual([]);
  });
});
