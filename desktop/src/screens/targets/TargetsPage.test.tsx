// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Targets page on the mock IPC: target_list, the reversible use plan run at once, and an
// unreadable target's removal through the destructive plan (WI-458). WI-839: pulses handed in
// as props reach the cards matched by the target's name; a target without one stays honestly
// unavailable, and the page itself runs no notifier read of its own.
import { afterEach, beforeEach, expect, mock, test } from 'bun:test';
import { clearMocks, mockIPC } from '@tauri-apps/api/mocks';
import { act, screen, waitFor, within } from '@testing-library/react';
import * as api from '../../ipc/api';
import { endedAwaySnapshot, resetEndedAway } from '../../ipc/away';
import type { TargetPulse } from '../../ipc/generated/TargetPulse';
import { resetLifecycle, sessionLocked } from '../../ipc/lifecycle';
import { installMockIpc, mockTargetStore } from '../../ipc/mock';
import { resetOperations } from '../../ipc/operations';
import { startPlan } from '../../ipc/plans';
import { appInfo, STORE_NOT_PRIVATE, STORE_PROBLEMS } from '../../test/fixtures';
import { renderScreen } from '../../test/screens';
import { settleIpc } from '../../test/settle';
import { tabHost } from '../../test/tab';
import { TargetsPage } from './TargetsPage';

/** A never-read pulse as the native mock builds one, with every fact the test overrides. */
const pulse = (over: Partial<TargetPulse> = {}): TargetPulse => ({
  target: 'prod-eu',
  health: 'unknown',
  approvals: null,
  approvalsUnknownReason: null,
  reach: null,
  platformVersion: null,
  checkedAt: null,
  lastContact: null,
  nextCheck: null,
  enabled: true,
  ...over,
});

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

test('lists the store: cards, the unreadable one shown, the CLI default tagged', async () => {
  renderScreen(
    <TargetsPage
      onSecurity={() => {}}
      onOpen={() => {}}
      openTargets={new Set()}
      onRemoved={() => {}}
    />,
  );
  expect(screen.getByRole('heading', { level: 1, name: 'Open a cluster' })).toBeDefined();
  expect(await screen.findByRole('article', { name: 'prod-eu' })).toBeDefined();
  expect(screen.getByRole('article', { name: 'broken' }).textContent).toContain('Cannot be read');
  expect(
    within(screen.getByRole('article', { name: 'prod-eu' })).getByText('CLI default'),
  ).toBeDefined();
  expect(
    within(screen.getByRole('article', { name: 'lab' })).queryByText('CLI default'),
  ).toBeNull();
  expect(screen.queryByText(/No data source yet/)).toBeNull();
  expect(screen.getByRole('button', { name: /Add target/ })).toBeDefined();
});

test('make default runs the reversible plan at once: no dialog, the tag moves, a toast', async () => {
  const user = renderScreen(
    <TargetsPage
      onSecurity={() => {}}
      onOpen={() => {}}
      openTargets={new Set()}
      onRemoved={() => {}}
    />,
  );
  await user.click(await screen.findByRole('button', { name: 'Make staging the CLI default' }));
  expect(await screen.findByText('staging is the CLI default now')).toBeDefined();
  await waitFor(() =>
    expect(
      within(screen.getByRole('article', { name: 'staging' })).getByText('CLI default'),
    ).toBeDefined(),
  );
  expect(
    within(screen.getByRole('article', { name: 'prod-eu' })).queryByText('CLI default'),
  ).toBeNull();
  expect(screen.queryByRole('dialog')).toBeNull();
});

/** The args of every `cmd` the page sends from now on (the mock still answers it). */
function sentArgs(cmd: string): Record<string, unknown>[] {
  const internals = (
    window as unknown as {
      __TAURI_INTERNALS__: { invoke: (cmd: string, args?: unknown, options?: unknown) => unknown };
    }
  ).__TAURI_INTERNALS__;
  const invoke = internals.invoke;
  const sent: Record<string, unknown>[] = [];
  internals.invoke = (c, args, options) => {
    if (c === cmd) sent.push({ ...(args as Record<string, unknown>) });
    return invoke(c, args, options);
  };
  return sent;
}

// Review #19: the card still offers Make default for a target that became the default since
// the page read the store (in a terminal): the plan changes nothing, so it is discarded unrun.
test('make default on a target that is the default already discards the plan unrun', async () => {
  const user = renderScreen(
    <TargetsPage
      onSecurity={() => {}}
      onOpen={() => {}}
      openTargets={new Set()}
      onRemoved={() => {}}
    />,
  );
  const button = await screen.findByRole('button', { name: 'Make staging the CLI default' });
  const meanwhile = await api.opPlanTargetUse('staging');
  await (await startPlan(meanwhile.opId)).ended;
  const plans = sentArgs('op_plan_target_use');
  const runs = sentArgs('op_execute');
  const discards = sentArgs('op_discard');
  await user.click(button);
  expect(await screen.findByText('staging is already the CLI default')).toBeDefined();
  expect(plans).toHaveLength(1);
  expect(runs).toEqual([]);
  expect(discards).toHaveLength(1);
});

test('a refused make default is shown on the page', async () => {
  const user = renderScreen(
    <TargetsPage
      onSecurity={() => {}}
      onOpen={() => {}}
      openTargets={new Set()}
      onRemoved={() => {}}
    />,
  );
  const button = await screen.findByRole('button', { name: 'Make lab the CLI default' });
  // Removed in a terminal meanwhile: the plan is refused with the names there are.
  clearMocks();
  mockIPC((cmd) =>
    cmd === 'op_plan_target_use'
      ? Promise.reject({
          code: 'apprafter::target::not_found',
          message: 'target `lab` not found (available: prod-eu, staging)',
          help: null,
          causes: [],
          fields: { name: 'lab', available: ['prod-eu', 'staging'] },
        })
      : null,
  );
  await user.click(button);
  expect((await screen.findByRole('alert')).textContent).toContain('target `lab` not found');
});

test('an open target switches to its tab; another opens one', async () => {
  const onOpen = mock();
  const user = renderScreen(
    <TargetsPage
      onSecurity={() => {}}
      onOpen={onOpen}
      openTargets={new Set(['lab'])}
      onRemoved={() => {}}
    />,
  );
  await user.click(await screen.findByRole('button', { name: 'Switch to lab' }));
  await user.click(screen.getByRole('button', { name: 'Open staging' }));
  expect(onOpen.mock.calls).toEqual([['lab'], ['staging']]);
});

test('an empty store says how to add one, and a dangling CLI default is named', async () => {
  clearMocks();
  mockIPC((cmd) =>
    cmd === 'target_list'
      ? { targets: [], unreadable: [], cliDefault: { status: 'missing', name: 'gone' } }
      : null,
  );
  renderScreen(
    <TargetsPage
      onSecurity={() => {}}
      onOpen={() => {}}
      openTargets={new Set()}
      onRemoved={() => {}}
    />,
  );
  expect(await screen.findByRole('heading', { name: 'No targets yet' })).toBeDefined();
  expect(screen.getByText('apprafter target add')).toBeDefined();
  expect(
    screen.getByText('The CLI default points at gone, which is not in the store.'),
  ).toBeDefined();
});

test('a CLI default that names an unreadable target: its card is tagged, and the page says so (review #12)', async () => {
  // In a terminal: broken (unreadable) became the CLI default.
  clearMocks();
  mockIPC((cmd) =>
    cmd === 'target_list'
      ? {
          targets: [],
          unreadable: [
            {
              name: 'broken',
              error: {
                code: 'apprafter::target::invalid_config',
                message: 'targets/broken/config.yaml: expected a mapping',
                help: null,
                causes: [],
                fields: {},
              },
            },
          ],
          cliDefault: { status: 'set', name: 'broken' },
        }
      : null,
  );
  renderScreen(
    <TargetsPage
      onSecurity={() => {}}
      onOpen={() => {}}
      openTargets={new Set()}
      onRemoved={() => {}}
    />,
  );
  const card = await screen.findByRole('article', { name: 'broken' });
  expect(within(card).getByText('CLI default')).toBeDefined();
  expect(
    screen.getByText(
      'The CLI default points at broken, which cannot be read: CLI commands that name no target fail until it is fixed.',
    ),
  ).toBeDefined();
});

test('a store that cannot be read says why', async () => {
  clearMocks();
  mockIPC((cmd) =>
    cmd === 'target_list'
      ? Promise.reject({
          code: null,
          message: 'cannot read the target store',
          help: null,
          causes: [],
          fields: {},
        })
      : null,
  );
  renderScreen(
    <TargetsPage
      onSecurity={() => {}}
      onOpen={() => {}}
      openTargets={new Set()}
      onRemoved={() => {}}
    />,
  );
  expect((await screen.findByRole('alert')).textContent).toContain('cannot read the target store');
  expect(screen.queryByRole('heading', { name: 'No targets yet' })).toBeNull();
});

test('the Add target card is enabled and opens the wizard', async () => {
  const user = renderScreen(
    <TargetsPage
      onSecurity={() => {}}
      onOpen={() => {}}
      openTargets={new Set()}
      onRemoved={() => {}}
    />,
  );
  const add = (await screen.findByRole('button', { name: /Add target/ })) as HTMLButtonElement;
  expect(add.disabled).toBe(false);
  expect(add.textContent).toContain('Hetzner Cloud token, region, machine');
  expect(add.textContent).not.toContain('Arrives in D.3');
  await user.click(add);
  expect(await screen.findByRole('dialog', { name: 'Add target' })).toBeDefined();
});

/** The page, its removals told to `onRemoved`. */
const page = (onRemoved: (name: string) => void = () => {}) =>
  renderScreen(
    <TargetsPage
      onSecurity={() => {}}
      onOpen={() => {}}
      openTargets={new Set()}
      onRemoved={onRemoved}
    />,
  );

// WI-458: the card of a target that cannot be read removes it through the same destructive plan
// as the Target screen's — its lines name the file, the name is typed, the run asks the owner —
// and a tab still open on it closes.
test('an unreadable card removes its target: the full plan, the typed name, then the gesture', async () => {
  const onRemoved = mock();
  const user = page(onRemoved);
  const card = await screen.findByRole('article', { name: 'broken' });
  const runs = sentArgs('op_execute');
  await user.click(within(card).getByRole('button', { name: 'Remove broken' }));
  const confirm = await screen.findByRole('dialog', { name: 'Remove target broken?' });
  expect(confirm.textContent).toContain('config.yaml cannot be read: expected a mapping');
  const go = within(confirm).getByRole('button', { name: 'Remove target' }) as HTMLButtonElement;
  expect(go.disabled).toBe(true);
  await user.type(within(confirm).getByLabelText(/Type broken to confirm/), 'broken');
  await user.click(go);
  await waitFor(() => expect(onRemoved).toHaveBeenCalledWith('broken'));
  expect(runs).toHaveLength(1);
  expect(await screen.findByText('Removed broken from this computer')).toBeDefined();
  await waitFor(() => expect(screen.queryByRole('article', { name: 'broken' })).toBeNull());
});

test('a refused removal is shown on the page', async () => {
  const user = page();
  const card = await screen.findByRole('article', { name: 'broken' });
  clearMocks();
  mockIPC((cmd) =>
    cmd === 'op_plan_target_remove'
      ? Promise.reject({
          code: 'apprafter::target::not_found',
          message: 'target `broken` not found (available: lab, prod-eu, staging)',
          help: null,
          causes: [],
          fields: { name: 'broken', available: ['lab', 'prod-eu', 'staging'] },
        })
      : null,
  );
  await user.click(within(card).getByRole('button', { name: 'Remove broken' }));
  expect((await screen.findByRole('alert')).textContent).toContain('target `broken` not found');
  expect(screen.queryByRole('dialog')).toBeNull();
});

// WI-483 (from N5): a change's failure is said on the page, and a lock unmounts it with the
// shell. Still shown when the app locks, it is kept for after the unlock, under the plan's title,
// with its code; a refusal before anything ran is not.
test('WI-483: a removal that fails, still shown when the app locks, is kept with its code', async () => {
  const user = page();
  const card = await screen.findByRole('article', { name: 'broken' });
  await user.click(within(card).getByRole('button', { name: 'Remove broken' }));
  const confirm = await screen.findByRole('dialog', { name: 'Remove target broken?' });
  // Removed by the CLI meanwhile: the run finds nothing to remove.
  const store = mockTargetStore();
  store.unreadable = store.unreadable.filter((target) => target.name !== 'broken');
  await user.type(within(confirm).getByLabelText(/Type broken to confirm/), 'broken');
  await user.click(within(confirm).getByRole('button', { name: 'Remove target' }));
  const panel = await screen.findByRole('alert');
  expect(panel.textContent).toContain('target `broken` not found');
  expect(endedAwaySnapshot()).toEqual([]);
  act(() => {
    sessionLocked();
  });
  const kept = endedAwaySnapshot();
  expect(kept).toHaveLength(1);
  expect(kept[0]?.text.startsWith('Remove target broken from this computer failed: ')).toBe(true);
  expect(kept[0]?.text).toContain('target `broken` not found');
  expect(kept[0]?.failed).toBe(true);
  expect(kept[0]?.code).toBe('apprafter::target::not_found');
});

test('WI-483: a refused removal, shown when the app locks, is not kept', async () => {
  const user = page();
  const card = await screen.findByRole('article', { name: 'broken' });
  clearMocks();
  mockIPC((cmd) =>
    cmd === 'op_plan_target_remove'
      ? Promise.reject({
          code: 'apprafter::target::not_found',
          message: 'target `broken` not found (available: lab, prod-eu, staging)',
          help: null,
          causes: [],
          fields: { name: 'broken', available: ['lab', 'prod-eu', 'staging'] },
        })
      : null,
  );
  await user.click(within(card).getByRole('button', { name: 'Remove broken' }));
  expect((await screen.findByRole('alert')).textContent).toContain('target `broken` not found');
  act(() => {
    sessionLocked();
  });
  expect(endedAwaySnapshot()).toEqual([]);
});

// WI-458 review #5: a removal started here goes on while the page is hidden (another tab shown,
// perhaps the removed target's own). Its tabs close and the store is read again the moment it
// ends; only the toast, which this page shows, waits for the page to be shown again.
test('a removal that ends while the page is hidden closes the tabs at once; the toast waits', async () => {
  const internals = (
    window as unknown as {
      __TAURI_INTERNALS__: { invoke: (cmd: string, args?: unknown, options?: unknown) => unknown };
    }
  ).__TAURI_INTERNALS__;
  const invoke = internals.invoke;
  let release: () => void = () => {};
  const held = new Promise<void>((resolve) => {
    release = resolve;
  });
  let executing = false;
  internals.invoke = async (cmd, args, options) => {
    if (cmd === 'op_execute') {
      executing = true;
      await held;
    }
    return invoke(cmd, args, options);
  };
  const onRemoved = mock();
  const tab = tabHost();
  const user = renderScreen(
    <tab.Tab>
      <TargetsPage
        onSecurity={() => {}}
        onOpen={() => {}}
        openTargets={new Set()}
        onRemoved={onRemoved}
      />
    </tab.Tab>,
  );
  const card = await screen.findByRole('article', { name: 'broken' });
  await user.click(within(card).getByRole('button', { name: 'Remove broken' }));
  const confirm = await screen.findByRole('dialog', { name: 'Remove target broken?' });
  await user.type(within(confirm).getByLabelText(/Type broken to confirm/), 'broken');
  await user.click(within(confirm).getByRole('button', { name: 'Remove target' }));
  await waitFor(() => expect(executing).toBe(true));
  tab.hide();
  await act(async () => {
    release();
    await settleIpc();
  });
  await waitFor(() => expect(onRemoved).toHaveBeenCalledWith('broken'));
  expect(screen.queryByText('Removed broken from this computer')).toBeNull();
  tab.show();
  expect(await screen.findByText('Removed broken from this computer')).toBeDefined();
  expect(onRemoved).toHaveBeenCalledTimes(1);
});

test('the line names the store and where its secrets are; Security › shows the Security page (WI-476)', async () => {
  const onSecurity = mock();
  const user = renderScreen(
    <TargetsPage
      onSecurity={onSecurity}
      onOpen={() => {}}
      openTargets={new Set()}
      onRemoved={() => {}}
    />,
  );
  expect(screen.getByText('Target store ~/.config/apprafter · Secrets: in files')).toBeDefined();
  const link = screen.getByRole('button', { name: 'Security page' });
  expect(link.textContent).toBe('Security ›');
  await user.click(link);
  expect(onSecurity).toHaveBeenCalledTimes(1);
});

test.each(STORE_PROBLEMS)(
  'a store whose lock state cannot be used is never protected on the line: %s',
  (_state, secrets) => {
    renderScreen(
      <TargetsPage
        onSecurity={() => {}}
        onOpen={() => {}}
        openTargets={new Set()}
        onRemoved={() => {}}
      />,
      { info: appInfo({ secrets }) },
    );
    expect(
      screen.getByText('Target store ~/.config/apprafter · Secrets: lock state cannot be used'),
    ).toBeDefined();
  },
);

// The controller's decision on critic M7 (WI-475): the line says that other accounts can change
// the store, never "protected" nor "in files", and still leads to the Security page.
test.each(STORE_NOT_PRIVATE)(
  'a store other accounts can change says so on the line, %s, and Security › is there',
  async (_state, secrets) => {
    const onSecurity = mock();
    const user = renderScreen(
      <TargetsPage
        onSecurity={onSecurity}
        onOpen={() => {}}
        openTargets={new Set()}
        onRemoved={() => {}}
      />,
      { info: appInfo({ secrets }) },
    );
    expect(
      screen.getByText(
        'Target store ~/.config/apprafter · Secrets: not used while other accounts can change this store',
      ),
    ).toBeDefined();
    await user.click(screen.getByRole('button', { name: 'Security page' }));
    expect(onSecurity).toHaveBeenCalledTimes(1);
  },
);

// WI-839: the page matches the delivered pulses to the cards by the target's name and passes
// each card its own pulse; it never asks, subscribes or derives one. A target the notifier
// does not know shows the missing-pulse projection, still distinct from notifications-off.
test('WI-839: delivered pulses reach the cards by name; an unknown target stays unavailable', async () => {
  const asks: string[] = [];
  const internals = (
    window as unknown as {
      __TAURI_INTERNALS__: { invoke: (cmd: string, args?: unknown, options?: unknown) => unknown };
    }
  ).__TAURI_INTERNALS__;
  const invoke = internals.invoke;
  internals.invoke = (cmd, args, options) => {
    if (cmd === 'notifier_info') asks.push(cmd);
    return invoke(cmd, args, options);
  };
  try {
    renderScreen(
      <TargetsPage
        onSecurity={() => {}}
        onOpen={() => {}}
        openTargets={new Set()}
        onRemoved={() => {}}
        pulses={[
          pulse({ target: 'staging', health: 'ok', approvals: 1 }),
          pulse({ target: 'lab', health: 'failing', enabled: false, approvals: null }),
        ]}
      />,
    );
    const staging = await screen.findByRole('article', { name: 'staging' });
    expect(within(staging).getByRole('img', { name: 'Healthy (last reported)' })).toBeDefined();
    expect(within(staging).getByText('1')).toBeDefined();
    expect(within(staging).queryByText('Notifications off')).toBeNull();
    const prod = screen.getByRole('article', { name: 'prod-eu' });
    expect(within(prod).getByRole('img', { name: 'Status unavailable' })).toBeDefined();
    expect(within(prod).queryByText('Notifications off')).toBeNull();
    const lab = screen.getByRole('article', { name: 'lab' });
    expect(within(lab).getByText('Notifications off')).toBeDefined();
    expect(
      within(lab).getByRole('img', { name: 'Notifications off · Failing (last reported)' }),
    ).toBeDefined();
    expect(within(lab).getByText('Approval count unavailable')).toBeDefined();
    // The page itself ran no notifier read: the pulses came through the props alone.
    expect(asks).toEqual([]);
  } finally {
    internals.invoke = invoke;
  }
});
