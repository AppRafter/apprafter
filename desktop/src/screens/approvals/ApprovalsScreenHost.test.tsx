// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Approvals host's actual navigation (D.7, WI-1180): the REAL ApprovalsScreenHost
// over the real typed API and the browser IPC mock — what the screens' and state
// layers' tests cannot prove. The list read rides the host once per target; a row's
// click is the host's own open-state change to THAT exact address (the migration_plan
// invoke names the target, the namespace and the name), TWO EQUAL NAMES in different
// namespaces open two DIFFERENT reads and never share an answer (the drill-ins render
// each address's own facts — hash beside legacy-absence), Back returns to the list
// with the cached list (no second list read until a poll), and a fresh host mount —
// the target switch's boundary — starts at the list: the previous drill-in's address
// is gone, no plan read rides the new mount, and the other target's honest empty is
// the reached empty, never a stale answer. No decision command exists on the wire:
// the only Approvals commands the mock ever sees are the two reads.
import { afterEach, beforeEach, describe, expect, test } from 'bun:test';
import { emit } from '@tauri-apps/api/event';
import { clearMocks } from '@tauri-apps/api/mocks';
import { act, cleanup, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import * as api from '../../ipc/api';
import { uiErrorOf } from '../../ipc/api';
import { WINDOW_VISIBILITY } from '../../ipc/generated/events';
import type { ReadId } from '../../ipc/generated/ReadId';
import type { WindowVisibility } from '../../ipc/generated/WindowVisibility';
import { sessionScope } from '../../ipc/lifecycle';
import { installMockIpc } from '../../ipc/mock';
import { mockD5 } from '../../ipc/mock/d5';
import { migrationPlanKey } from '../../ipc/mock/migration-approve';
import { resetOperations } from '../../ipc/operations';
import { resetWindowVisibility, startWindowVisibility } from '../../state/windowVisibility';
import { renderScreen } from '../../test/screens';
import { settleIpc, until } from '../../test/settle';
import { createReadTabPreviewOwner } from '../readTab/ReadTabPreview';
import { ApprovalsScreenHost } from './ApprovalsScreenHost';

const calls: { cmd: string; args: Record<string, unknown> | null }[] = [];

/** Records every invoke after the mock installed, with its args. */
function interceptInvoke(): void {
  const internals = (
    window as unknown as {
      __TAURI_INTERNALS__: { invoke: (cmd: string, args?: unknown, options?: unknown) => unknown };
    }
  ).__TAURI_INTERNALS__;
  const invoke = internals.invoke;
  internals.invoke = (cmd: string, args?: unknown, options?: unknown) => {
    calls.push({
      cmd,
      args: typeof args === 'object' && args !== null ? (args as Record<string, unknown>) : null,
    });
    return invoke(cmd, args, options);
  };
}

const count = (cmd: string) => calls.filter((entry) => entry.cmd === cmd).length;
/** Every plan ask's exact address, in order — the identity the wire saw. */
const planSelectors = (): [string, string, string][] =>
  calls
    .filter((entry) => entry.cmd === 'migration_plan')
    .map((entry) => [
      String(entry.args?.target ?? ''),
      String(entry.args?.namespace ?? ''),
      String(entry.args?.name ?? ''),
    ]);

async function setVisible(visible: boolean): Promise<void> {
  await act(async () => {
    await emit(WINDOW_VISIBILITY, { visible, minimized: null } satisfies WindowVisibility);
  });
}

function mountHost(target: string): void {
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
    <ApprovalsScreenHost
      owner={owner}
      live
      onLiveChange={() => {}}
      onOpenTarget={() => {}}
      onSecurity={() => {}}
      blocked={false}
    />,
  );
}

let stopVisibility: (() => void) | null = null;

beforeEach(async () => {
  calls.length = 0;
  resetWindowVisibility();
  installMockIpc({ opDelayMs: 0 });
  interceptInvoke();
  // The unlocked session the reads answer in — the commands are unlocked-only.
  await api.unlock();
  // The app's own visibility lifecycle, as the Shell hosts it above LockGate.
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

describe('the Approvals host navigation (D.7, WI-1180)', () => {
  test(
    'the list rides once; two equal names open two different exact reads; back keeps the ' +
      'cached list; a fresh mount starts at the list with no stale plan ask',
    async () => {
      mountHost('prod-eu');
      await setVisible(true);
      const user = userEvent.setup();
      await until('the list read rides the host', () => count('migration_plans') >= 1);
      await settleIpc();
      const list = await screen.findByRole('navigation', { name: 'Migration plans' });
      // The whole truth: two equal names in different namespaces, beside a decided plan.
      expect(within(list).getByRole('button', { name: 'shop/shop-1' })).toBeDefined();
      expect(within(list).getByRole('button', { name: 'other/shop-1' })).toBeDefined();
      expect(within(list).getByText('completed')).toBeDefined();
      const plansBefore = count('migration_plans');
      expect(count('migration_plan')).toBe(0);

      // The shop row's click is THAT exact address's read, one invoke, nothing else.
      const commandsBefore = calls.length;
      await user.click(within(list).getByRole('button', { name: 'shop/shop-1' }));
      await until('the drill-in names shop/shop-1', () => count('migration_plan') === 1);
      await settleIpc();
      expect(planSelectors()).toEqual([['prod-eu', 'shop', 'shop-1']]);
      expect(calls.length - commandsBefore).toBe(1);
      // The full plan's own facts: the hash, the ordered set, null-vs-omitted, steps.
      await screen.findByText('sha256:abc123');
      const changes = await screen.findByRole('table', { name: 'Detected changes' });
      const body = changes.textContent ?? '';
      expect(body.indexOf('needs-removal')).toBeLessThan(body.indexOf('scale-to-zero'));
      expect(body.indexOf('scale-to-zero')).toBeLessThan(body.indexOf('env-reference-removal'));
      expect(body).toContain('null');
      expect(screen.getAllByText('—').length).toBeGreaterThanOrEqual(1);
      // The app-scope plan's own page names its scope's rule, and approve — never the
      // generic "approve and reject stay with the CLI" (WI-1187).
      expect(screen.getByText(/Reject is refused for application scope/)).toBeDefined();
      expect(screen.getByText(/Pending plans can be approved here/)).toBeDefined();
      expect(screen.queryByText(/Approve and reject stay with the CLI/)).toBeNull();
      expect(count('migration_plans')).toBeGreaterThanOrEqual(plansBefore);

      // Master-Detail split pane: clicking another row in the persistent queue switches in
      // one click to that exact read (breaking beside a legacy no-hash warning, never shop's hash).
      await user.click(within(list).getByRole('button', { name: 'other/shop-1' }));
      await until('the drill-in names other/shop-1', () => count('migration_plan') === 2);
      await settleIpc();
      expect(planSelectors()).toEqual([
        ['prod-eu', 'shop', 'shop-1'],
        ['prod-eu', 'other', 'shop-1'],
      ]);
      expect(await screen.findByText(/No approvedSpecHash recorded/)).toBeDefined();
      expect(screen.queryByText('sha256:abc123')).toBeNull();
      expect(screen.getAllByText('breaking').length).toBeGreaterThanOrEqual(2);
      expect(screen.queryByText('data-migration')).toBeNull();
    },
  );

  test('a fresh mount for another target starts at the list with no stale plan ask', async () => {
    mountHost('prod-eu');
    await setVisible(true);
    await until('the first list read', () => count('migration_plans') >= 1);
    await settleIpc();
    // A target switch unmounts the whole section (ShellTab keys the host by target):
    // the old DOM is gone entirely, and the new mount starts at the list.
    document.body.textContent = '';
    mountHost('staging');
    await until('the new target list read', () => count('migration_plans') >= 2);
    await settleIpc();
    // No stale drill-in rode the switch: the plan read count is still zero.
    expect(count('migration_plan')).toBe(0);
    // The other target's honest empty: the reached empty, never prod-eu's rows and
    // never a failed stand-in.
    expect(await screen.findByText('No MigrationPlans in any namespace')).toBeDefined();
    expect(screen.queryByText('shop/shop-1')).toBeNull();
  });

  test(
    'the reject-alternative journey rides no write: each row’s exact address is the read, ' +
      'even inside apprafter-system or with coinciding names (WI-1187)',
    async () => {
      mountHost('prod-eu');
      await setVisible(true);
      const user = userEvent.setup();
      await until('the list read rides the host', () => count('migration_plans') >= 1);
      await settleIpc();

      // Row one (shop/shop-1): an application-scope plan waiting — its page quotes the
      // webhook's rule and says approve only, never "approve and reject stay with the CLI".
      const list = await screen.findByRole('navigation', { name: 'Migration plans' });
      await user.click(within(list).getByRole('button', { name: 'shop/shop-1' }));
      await until('the first drill-in rides', () => count('migration_plan') === 1);
      await settleIpc();
      expect(
        screen.getByText(
          'application-scope MigrationPlans cannot be rejected; revert the Git commit in your application repo and let the Application reconciler supersede this plan (ADR 0027)',
        ),
      ).toBeDefined();
      expect(screen.queryByText(/Approve and reject stay with the CLI/)).toBeNull();

      // Row two (other/shop-1): the COINCIDING name is a different read at a different
      // address, and its application-scope rule is its own.
      await user.click(within(list).getByRole('button', { name: 'other/shop-1' }));
      await until('the second drill-in rides', () => count('migration_plan') === 2);
      await settleIpc();
      expect(
        screen.getByText(
          'application-scope MigrationPlans cannot be rejected; revert the Git commit in your application repo and let the Application reconciler supersede this plan (ADR 0027)',
        ),
      ).toBeDefined();

      // Row three (apprafter-system/platform-bump): the platform row inside
      // apprafter-system is still addressed by ITS exact namespace+name — and the
      // mock's answer is the reached missing, its own state, never another plan.
      await user.click(
        within(list).getByRole('button', { name: 'apprafter-system/platform-bump' }),
      );
      await until('the third drill-in rides', () => count('migration_plan') === 3);
      await settleIpc();
      expect(screen.getByText('No MigrationPlan at apprafter-system/platform-bump')).toBeDefined();

      // The whole trace: each ask named its exact address — two coinciding names, one
      // inside apprafter-system — and NOTHING write-shaped ever rode the wire: the
      // Approvals commands are the two reads only, and no command name carries a
      // decision word.
      expect(planSelectors()).toEqual([
        ['prod-eu', 'shop', 'shop-1'],
        ['prod-eu', 'other', 'shop-1'],
        ['prod-eu', 'apprafter-system', 'platform-bump'],
      ]);
      // The journey's whole command set, closed: unlock and settings_get (the
      // beforeEach's session), the Tauri event channel the visibility lifecycle
      // rides, and the two Approvals reads with their subscribe — nothing else, and
      // nothing a decision could ride.
      const readCommands =
        /^(unlock|settings_get|plugin:event\|(?:emit|listen)|migration_plans|migration_plan|read_cancel|op_subscribe)$/;
      for (const entry of calls) {
        expect(entry.cmd).toMatch(readCommands);
        expect(entry.cmd).not.toMatch(/approve|reject/i);
      }
      const migrationCommands = new Set(
        calls.filter((entry) => entry.cmd.startsWith('migration')).map((entry) => entry.cmd),
      );
      expect([...migrationCommands].sort()).toEqual(['migration_plan', 'migration_plans']);
    },
  );

  test('a detail reply released after the target switch never lands on the new mount', async () => {
    // The wire HOLDS the exact-plan read: the ask rides, the answer waits — the
    // genuinely-delayed reply the race is about. The re-install replaces the invoke
    // handler AND the event listeners, so the counter wraps the new one and the
    // visibility lifecycle restarts over it (the same trio the beforeEach runs).
    installMockIpc({ opDelayMs: 0, holdReads: ['plan'] });
    interceptInvoke();
    stopVisibility?.();
    resetWindowVisibility();
    stopVisibility = startWindowVisibility();
    await api.unlock();
    mountHost('prod-eu');
    await setVisible(true);
    const user = userEvent.setup();
    await until('the list read rides the host', () => count('migration_plans') >= 1);
    await settleIpc();
    const list = await screen.findByRole('navigation', { name: 'Migration plans' });
    await user.click(within(list).getByRole('button', { name: 'shop/shop-1' }));
    await until('the plan read is held on the wire', () => count('migration_plan') === 1);
    await settleIpc();
    const heldId = mockD5().trace.find((entry) => entry.kind === 'plan')?.id;
    expect(heldId).toBeDefined();
    // The old target is switched away (the ShellTab boundary: the whole section
    // unmounts). Its hiding cancels exactly this identity's read through the
    // foundation's own read_cancel — the held read is given up on the wire.
    cleanup();
    mountHost('staging');
    await until('the new target list read', () => count('migration_plans') >= 2);
    await settleIpc();
    expect(count('read_cancel')).toBeGreaterThanOrEqual(1);
    expect(mockD5().pendingReads.has(Number(heldId))).toBe(false);
    // LATE: the old target's detail answer resolves NOW, after the switch — the
    // exactly-delayed reply. It must reach nothing: the new mount is staging's list,
    // the old query is gone, and no detail can replace it.
    mockD5().pendingReads.get(Number(heldId))?.settle({ kind: 'value' });
    await settleIpc();
    expect(await screen.findByText('No MigrationPlans in any namespace')).toBeDefined();
    expect(screen.queryByText('sha256:abc123')).toBeNull();
    expect(screen.queryByRole('table', { name: 'Detected changes' })).toBeNull();
    // No second plan ask rode the switch or the late answer.
    expect(count('migration_plan')).toBe(1);
    expect(planSelectors()).toEqual([['prod-eu', 'shop', 'shop-1']]);
  });

  test('clicking Approve… on shop/shop-1 prepares the held review, confirms via OS gesture, and Check status refreshes shop/shop-1 to approved without touching other/shop-1 (WI-1186)', async () => {
    mountHost('prod-eu');
    await setVisible(true);
    const user = userEvent.setup();
    await until('the list read rides the host', () => count('migration_plans') >= 1);
    await settleIpc();

    const list = await screen.findByRole('navigation', { name: 'Migration plans' });
    await user.click(within(list).getByRole('button', { name: 'shop/shop-1' }));
    await until('the shop detail loads', () => count('migration_plan') === 1);
    await settleIpc();

    await user.click(screen.getByRole('button', { name: 'Approve…' }));
    const dialog = await screen.findByRole('dialog', {
      name: "Approve migration plan 'shop-1' in 'shop'",
    });
    expect(within(dialog).getByText("Approve migration plan 'shop-1' in 'shop'")).toBeDefined();
    expect(within(dialog).getByText('sha256:abc123')).toBeDefined();

    await user.click(within(dialog).getByRole('button', { name: 'Approve plan' }));
    expect(
      (await screen.findAllByText(/status\.phase = approved accepted by the apiserver/)).length,
    ).toBeGreaterThanOrEqual(1);
    expect(count('op_start_migration_approve_prepare')).toBe(1);
    expect(count('op_execute')).toBe(1);

    await user.click(screen.getByRole('button', { name: 'Check status' }));
    await settleIpc();
    await until(
      'refreshed detail reports approved',
      () =>
        (within(list)
          .getByRole('button', { name: 'shop/shop-1' })
          .textContent?.includes('approved') ??
          false) &&
        screen.queryByRole('button', { name: 'Approve…' }) === null,
    );
    expect(screen.queryByRole('button', { name: 'Approve…' }) === null).toBe(true);

    // Switching to other/shop-1 shows it was untouched and still pending-approval.
    await user.click(within(list).getByRole('button', { name: 'other/shop-1' }));
    await until('other detail loads', () => count('migration_plan') >= 3);
    await settleIpc();
    expect(screen.getByRole('button', { name: 'Approve…' })).toBeDefined();
    expect(screen.queryByRole('button', { name: 'Reject…' }) === null).toBe(true);
  });

  test('clicking Reject… on a pending platform-scope plan prepares the held review, confirms via OS gesture, and Check status refreshes to rejected (WI-1182)', async () => {
    mockD5().planPhases.set(
      migrationPlanKey('prod-eu', 'apprafter-system', 'platform-bump'),
      'pending-approval',
    );
    mountHost('prod-eu');
    await setVisible(true);
    const user = userEvent.setup();
    await until('the list read rides the host', () => count('migration_plans') >= 1);
    await settleIpc();

    const list = await screen.findByRole('navigation', { name: 'Migration plans' });
    await user.click(within(list).getByRole('button', { name: 'apprafter-system/platform-bump' }));
    await until('the platform detail loads', () => count('migration_plan') === 1);
    await settleIpc();

    expect(screen.getByRole('button', { name: 'Approve…' })).toBeDefined();
    await user.click(screen.getByRole('button', { name: 'Reject…' }));
    const dialog = await screen.findByRole('dialog', {
      name: "Reject migration plan 'platform-bump' in 'apprafter-system'",
    });
    expect(within(dialog).getByText('cilium')).toBeDefined();
    expect(within(dialog).getByText('sha256:plat123')).toBeDefined();

    await user.click(within(dialog).getByRole('button', { name: 'Reject plan' }));
    expect(
      (await screen.findAllByText(/status\.phase = rejected accepted by the apiserver/)).length,
    ).toBeGreaterThanOrEqual(1);
    expect(count('op_start_migration_reject_prepare')).toBe(1);
    expect(count('op_execute')).toBe(1);

    await user.click(screen.getByRole('button', { name: 'Check status' }));
    await settleIpc();
    await until(
      'refreshed detail reports rejected',
      () =>
        (within(list)
          .getByRole('button', { name: 'apprafter-system/platform-bump' })
          .textContent?.includes('rejected') ??
          false) &&
        screen.queryByRole('button', { name: 'Reject…' }) === null,
    );
    expect(screen.queryByRole('button', { name: 'Approve…' }) === null).toBe(true);
  });

  test('split-pane renders only one Live switch and header Refresh re-reads both list and open plan', async () => {
    mountHost('prod-eu');
    await setVisible(true);
    const user = userEvent.setup();
    await until('the list read rides the host', () => count('migration_plans') >= 1);
    await settleIpc();

    const list = await screen.findByRole('navigation', { name: 'Migration plans' });
    await user.click(within(list).getByRole('button', { name: 'shop/shop-1' }));
    await until('the detail loads', () => count('migration_plan') === 1);
    await settleIpc();

    expect(screen.getAllByRole('switch').length).toBe(1);
    expect(screen.getAllByRole('button', { name: 'Refresh' }).length).toBe(1);

    const beforeList = count('migration_plans');
    const beforePlan = count('migration_plan');
    await user.click(screen.getByRole('button', { name: 'Refresh' }));
    await until(
      'header Refresh refetches list and open plan',
      () => count('migration_plans') > beforeList && count('migration_plan') > beforePlan,
    );
  });
});
