// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The target's Notifications row (WI-819) on the mock IPC: the switch shows
// the producer's own pulse and nothing else — a pending Shell answer is a
// disabled reading state, a refused one its words with a Retry, a target
// the notifier has not reported waits disabled, a store whose settings
// cannot be read shows the accepted banner with every switch off, and the
// write waits for the ack and its read-back with no optimistic flip (a
// refusal toasts and the producer's value stands).
import { afterEach, beforeEach, expect, test } from 'bun:test';
import { QueryClientProvider } from '@tanstack/react-query';
import { clearMocks } from '@tauri-apps/api/mocks';
import { act, cleanup, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { ToastProvider, ToastViewport } from '../../components/Toast';
import * as api from '../../ipc/api';
import type { NotifierInfo } from '../../ipc/generated/NotifierInfo';
import { newScope, resetLifecycle } from '../../ipc/lifecycle';
import { installMockIpc } from '../../ipc/mock';
import { NOTIFIER_INFO_KEY } from '../../state/inbox';
import { createQueryClient } from '../../state/queryClient';
import { ScopeContext } from '../../state/scope';
import { settleIpc } from '../../test/settle';
import { TargetNotifications } from './TargetNotifications';

const REFUSAL = {
  code: 'apprafter::desktop::store_refused',
  message: 'the store refused this ask',
  help: null,
  causes: [],
  fields: {},
};

beforeEach(async () => {
  installMockIpc({ opDelayMs: 0 });
  await api.unlock();
});

afterEach(async () => {
  cleanup();
  await settleIpc();
  resetLifecycle();
  clearMocks();
});

/** The Shell-owned entry as the real owner leaves it: fetched, fetcher kept. */
async function seed(client: ReturnType<typeof createQueryClient>): Promise<NotifierInfo> {
  return client.fetchQuery({ queryKey: NOTIFIER_INFO_KEY, queryFn: api.notifierInfo });
}

async function mount() {
  const client = createQueryClient();
  await seed(client);
  const user = userEvent.setup();
  render(
    <QueryClientProvider client={client}>
      <ToastProvider>
        <TargetNotifications target="prod-eu" secretsMode="files" />
        <ToastViewport />
      </ToastProvider>
    </QueryClientProvider>,
  );
  return { user, client };
}

const switchOf = () => screen.getByRole('switch', { name: 'Notifications' }) as HTMLButtonElement;

test('the switch shows the producer pulse and the reported policy line', async () => {
  await mount();
  expect(
    await screen.findByText('Notification checks continue while the app is locked'),
  ).toBeDefined();
  expect(switchOf().getAttribute('aria-checked')).toBe('true');
});

test('a flip waits for the ack and its read-back, then shows the native value', async () => {
  const { user } = await mount();
  const asked = await askOf('notifier_set_target');
  await user.click(switchOf());
  await waitFor(() => expect(asked()).toEqual([{ target: 'prod-eu', enabled: false }]));
  await waitFor(() =>
    expect((switchOf() as HTMLButtonElement).getAttribute('aria-checked')).toBe('false'),
  );
  await waitFor(() => expect((switchOf() as HTMLButtonElement).disabled).toBe(false));
});

test('a refused write toasts and the producer value stands', async () => {
  const internals = (
    window as unknown as {
      __TAURI_INTERNALS__: { invoke: (cmd: string, args?: unknown, options?: unknown) => unknown };
    }
  ).__TAURI_INTERNALS__;
  const invoke = internals.invoke;
  internals.invoke = (cmd, args, options) =>
    cmd === 'notifier_set_target' ? Promise.reject({ ...REFUSAL }) : invoke(cmd, args, options);
  const { user } = await mount();
  await user.click(switchOf());
  expect(await screen.findByText('the store refused this ask')).toBeDefined();
  expect(switchOf().getAttribute('aria-checked')).toBe('true');
});

test('no Shell answer yet is a disabled reading state, never a default', async () => {
  const client = createQueryClient();
  render(
    <QueryClientProvider client={client}>
      <ToastProvider>
        <TargetNotifications target="prod-eu" secretsMode="files" />
        <ToastViewport />
      </ToastProvider>
    </QueryClientProvider>,
  );
  expect(await screen.findByText('Reading notification settings…')).toBeDefined();
  expect((switchOf() as HTMLButtonElement).disabled).toBe(true);
});

test('a target the notifier has not reported waits disabled, off, never default-on', async () => {
  const client = createQueryClient();
  await client.fetchQuery({ queryKey: NOTIFIER_INFO_KEY, queryFn: api.notifierInfo });
  client.setQueryData<NotifierInfo>(NOTIFIER_INFO_KEY, (current) => ({
    ...(current as NotifierInfo),
    targets: [],
  }));
  render(
    <QueryClientProvider client={client}>
      <ToastProvider>
        <TargetNotifications target="ghost" secretsMode="files" />
        <ToastViewport />
      </ToastProvider>
    </QueryClientProvider>,
  );
  expect(await screen.findByText('The notifier has not reported this target yet.')).toBeDefined();
  expect(switchOf().disabled).toBe(true);
  expect(switchOf().getAttribute('aria-checked')).toBe('false');
});

test('unreadable settings keep the row off, still, with the accepted banner', async () => {
  const client = createQueryClient();
  const info = await seed(client);
  client.setQueryData<NotifierInfo>(NOTIFIER_INFO_KEY, {
    ...info,
    state: { status: 'settings_unreadable' },
    targets: info.targets.map((row) => ({ ...row, enabled: false })),
  });
  render(
    <QueryClientProvider client={client}>
      <ToastProvider>
        <TargetNotifications target="prod-eu" secretsMode="files" />
        <ToastViewport />
      </ToastProvider>
    </QueryClientProvider>,
  );
  expect(
    await screen.findByText(
      "Notification settings could not be read — check each target's Notifications",
    ),
  ).toBeDefined();
  expect(switchOf().getAttribute('aria-checked')).toBe('false');
  // Unreadable settings cannot honestly persist a preference: no write repairs that state.
  expect(switchOf().disabled).toBe(true);
});

test('a rename retires the old write; the visible control saves to the new target', async () => {
  const client = createQueryClient();
  await seed(client);
  // The tab's scope, and the scope a rename replaces it with while the same
  // Target screen is reused: the keyed leaf remounts on the new name.
  const before = newScope(null).scope;
  const after = newScope(null).scope;
  const user = userEvent.setup();
  const view = render(
    <QueryClientProvider client={client}>
      <ToastProvider>
        <ScopeContext value={before}>
          <TargetNotifications key="staging" target="staging" secretsMode="files" />
        </ScopeContext>
        <ToastViewport />
      </ToastProvider>
    </QueryClientProvider>,
  );
  const checked = () => switchOf().getAttribute('aria-checked');
  expect(checked()).toBe('true');

  // The old target's write starts and holds at the ack.
  let release!: () => void;
  const held = new Promise<null>((resolve) => {
    release = () => resolve(null);
  });
  const internals = (
    window as unknown as {
      __TAURI_INTERNALS__: { invoke: (cmd: string, args?: unknown, options?: unknown) => unknown };
    }
  ).__TAURI_INTERNALS__;
  const invoke = internals.invoke;
  const sent: Record<string, unknown>[] = [];
  internals.invoke = (cmd, args, options) => {
    if (cmd === 'notifier_set_target') {
      const { target, enabled } = (args ?? {}) as { target?: string; enabled?: boolean };
      sent.push({ target: String(target), enabled: Boolean(enabled) });
      if (target === 'staging') return held;
    }
    return invoke(cmd, args, options);
  };
  await user.click(switchOf());
  expect(sent).toEqual([{ target: 'staging', enabled: false }]);
  expect(switchOf().disabled).toBe(true);

  // The rename: same screen, replaced scope, keyed leaf remounts on the new name.
  act(() => {
    view.rerender(
      <QueryClientProvider client={client}>
        <ToastProvider>
          <ScopeContext value={after}>
            <TargetNotifications key="prod-eu" target="prod-eu" secretsMode="files" />
          </ScopeContext>
          <ToastViewport />
        </ToastProvider>
      </QueryClientProvider>,
    );
  });
  // The new control shows its OWN producer value and is free, never stuck busy.
  expect(checked()).toBe('true');
  expect(switchOf().disabled).toBe(false);

  // The old ack lands after the rename: the retired write's continuation
  // runs no read-back, no toast, and nothing writes to the new target.
  await act(async () => {
    release();
  });
  await new Promise((resolve) => setTimeout(resolve, 0));
  expect(sent).toEqual([{ target: 'staging', enabled: false }]);
  expect(screen.queryByText(/did not confirm/)).toBeNull();
  expect(checked()).toBe('true');

  // The renamed visible control saves to the NEW target.
  await user.click(switchOf());
  await waitFor(() =>
    expect(sent).toEqual([
      { target: 'staging', enabled: false },
      { target: 'prod-eu', enabled: false },
    ]),
  );
  await waitFor(() => expect(checked()).toBe('false'));
});

test('a refused read shows its words and Retry re-reads the same Shell-owned query', async () => {
  const client = createQueryClient();
  let succeed = false;
  // The refused answer is the entry's state, not the test's failure.
  await client
    .fetchQuery({
      queryKey: NOTIFIER_INFO_KEY,
      queryFn: () => (succeed ? api.notifierInfo() : Promise.reject({ ...REFUSAL })),
    })
    .catch(() => null);
  const user = userEvent.setup();
  render(
    <QueryClientProvider client={client}>
      <ToastProvider>
        <TargetNotifications target="prod-eu" secretsMode="files" />
        <ToastViewport />
      </ToastProvider>
    </QueryClientProvider>,
  );
  expect(await screen.findByText('the store refused this ask')).toBeDefined();
  expect(screen.getByRole('button', { name: 'Retry' })).toBeDefined();
  succeed = true;
  await user.click(screen.getByRole('button', { name: 'Retry' }));
  expect(
    await screen.findByText('Notification checks continue while the app is locked'),
  ).toBeDefined();
  expect(switchOf().getAttribute('aria-checked')).toBe('true');
});

test('a refused store explains itself, its reason and the retry — never a wait (WI-971)', async () => {
  const client = createQueryClient();
  let succeed = false;
  await client.fetchQuery({
    queryKey: NOTIFIER_INFO_KEY,
    queryFn: (): Promise<NotifierInfo> =>
      succeed
        ? api.notifierInfo()
        : Promise.resolve({
            state: { status: 'store_refused', reason: { ...REFUSAL } },
            targets: [],
          }),
  });
  const user = userEvent.setup();
  render(
    <QueryClientProvider client={client}>
      <ToastProvider>
        <TargetNotifications target="prod-eu" secretsMode="files" />
        <ToastViewport />
      </ToastProvider>
    </QueryClientProvider>,
  );
  // The current global refusal leads: the word, the carried reason, the action.
  expect(
    await screen.findByText('Notifications are paused: the target store could not be used'),
  ).toBeDefined();
  expect(screen.getByText('the store refused this ask')).toBeDefined();
  expect(screen.getByRole('button', { name: 'Retry' })).toBeDefined();
  // The row is not a "has not reported" wait, and the switch is not an off fact.
  expect(screen.queryByText('The notifier has not reported this target yet.')).toBeNull();
  expect(switchOf().disabled).toBe(true);
  // The retry re-reads the same Shell-owned query; recovery shows the row as it is.
  succeed = true;
  await user.click(screen.getByRole('button', { name: 'Retry' }));
  expect(
    await screen.findByText('Notification checks continue while the app is locked'),
  ).toBeDefined();
  expect(switchOf().disabled).toBe(false);
  expect(switchOf().getAttribute('aria-checked')).toBe('true');
});

test('under a refused store a saved preference still toggles, both directions (WI-971)', async () => {
  const internals = (
    window as unknown as {
      __TAURI_INTERNALS__: { invoke: (cmd: string, args?: unknown, options?: unknown) => unknown };
    }
  ).__TAURI_INTERNALS__;
  const invoke = internals.invoke;
  let saved = false;
  internals.invoke = (cmd, args, options) => {
    if (cmd === 'notifier_set_target') {
      saved = Boolean((args as { enabled?: boolean } | undefined)?.enabled);
    }
    if (cmd === 'notifier_info') {
      // The refusal stands; the retained row carries the producer's saved value.
      return Promise.resolve({
        state: { status: 'store_refused', reason: { ...REFUSAL } },
        targets: [
          {
            target: 'prod-eu',
            health: 'unknown',
            approvals: null,
            approvalsUnknownReason: null,
            reach: null,
            platformVersion: null,
            checkedAt: null,
            lastContact: null,
            nextCheck: null,
            enabled: saved,
          },
        ],
      });
    }
    return invoke(cmd, args, options);
  };
  const { user, client } = await mount();
  expect(await screen.findByText('the store refused this ask')).toBeDefined();
  expect(switchOf().disabled).toBe(false);
  expect(switchOf().getAttribute('aria-checked')).toBe('false');
  // A previously disabled target re-enables; the ack's read-back confirms under the refusal.
  await user.click(switchOf());
  await waitFor(() =>
    expect((switchOf() as HTMLButtonElement).getAttribute('aria-checked')).toBe('true'),
  );
  expect(screen.getByText('the store refused this ask')).toBeDefined();
  // …and disables again.
  await user.click(switchOf());
  await waitFor(() =>
    expect((switchOf() as HTMLButtonElement).getAttribute('aria-checked')).toBe('false'),
  );
  expect(client.getQueryData<NotifierInfo>(NOTIFIER_INFO_KEY)?.state).toEqual({
    status: 'store_refused',
    reason: { ...REFUSAL },
  });
});

test('a second instance is said before the row; the saved preference stays available (WI-971)', async () => {
  const client = createQueryClient();
  const info = await seed(client);
  client.setQueryData<NotifierInfo>(NOTIFIER_INFO_KEY, {
    ...info,
    state: { status: 'second_instance' },
  });
  render(
    <QueryClientProvider client={client}>
      <ToastProvider>
        <TargetNotifications target="prod-eu" secretsMode="files" />
        <ToastViewport />
      </ToastProvider>
    </QueryClientProvider>,
  );
  expect(await screen.findByText('Another AppRafter is checking these targets')).toBeDefined();
  expect(screen.getByText('Notification checks continue while the app is locked')).toBeDefined();
  expect(switchOf().disabled).toBe(false);
  expect(switchOf().getAttribute('aria-checked')).toBe('true');
});

test('no targets watched is said before any per-target row (WI-971)', async () => {
  const client = createQueryClient();
  const info = await seed(client);
  client.setQueryData<NotifierInfo>(NOTIFIER_INFO_KEY, {
    ...info,
    state: { status: 'no_targets' },
    targets: info.targets.map((row) => ({ ...row, enabled: false })),
  });
  render(
    <QueryClientProvider client={client}>
      <ToastProvider>
        <TargetNotifications target="prod-eu" secretsMode="files" />
        <ToastViewport />
      </ToastProvider>
    </QueryClientProvider>,
  );
  expect(await screen.findByText('No targets are being watched for notifications')).toBeDefined();
  // The retained row is the producer's own off value, and the write can persist: on it goes.
  expect(switchOf().disabled).toBe(false);
  expect(switchOf().getAttribute('aria-checked')).toBe('false');
});

/** The arguments of every `cmd` the page sends from here on. */
async function askOf(cmd: string): Promise<() => Record<string, unknown>[]> {
  const internals = (
    window as unknown as {
      __TAURI_INTERNALS__: { invoke: (c: string, args?: unknown, options?: unknown) => unknown };
    }
  ).__TAURI_INTERNALS__;
  const invoke = internals.invoke;
  const sent: Record<string, unknown>[] = [];
  internals.invoke = (c, args, options) => {
    if (c === cmd) sent.push({ ...(args as Record<string, unknown>) });
    return invoke(c, args, options);
  };
  return () => sent;
}
