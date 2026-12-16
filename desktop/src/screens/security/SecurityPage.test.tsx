// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Security page on the mock IPC (WI-476; D.4a §3.14): the store and every target it covers,
// its report, and the store lock's flows — moved here with their tests from Settings › Lock
// (LockSettings.test.tsx at cb9c74e0), each run from the page now, as the app's own overlays.
import { afterEach, describe, expect, mock, test } from 'bun:test';
import { QueryClientProvider } from '@tanstack/react-query';
import { clearMocks } from '@tauri-apps/api/mocks';
import { act, cleanup, render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { type Schedule, ToastProvider, ToastViewport } from '../../components/Toast';
import * as api from '../../ipc/api';
import { endedAwaySnapshot, resetEndedAway } from '../../ipc/away';
import type { LockOffPlan } from '../../ipc/generated/LockOffPlan';
import type { SecretsMode } from '../../ipc/generated/SecretsMode';
import type { JsonValue } from '../../ipc/generated/serde_json/JsonValue';
import type { UiError } from '../../ipc/generated/UiError';
import { resetHeldPlans } from '../../ipc/heldPlans';
import { resetLifecycle, sessionLocked } from '../../ipc/lifecycle';
import { installMockIpc, mockOps } from '../../ipc/mock';
import { MOCK_RECOVERY_KEY, MOCK_STORE_PASSWORD } from '../../ipc/mock/lock';
import { resetOperations } from '../../ipc/operations';
import { PlatformGate } from '../../shell/PlatformGate';
import {
  ACTION_LABELS,
  BACKED_OUT_TOAST,
  FINISH_TITLE,
  PROTECT_TITLE,
  RESTART_NOTE,
  STOP_FINISH_TITLE,
  STOP_TITLE,
  STOPPED_TOAST,
  STORE_NOT_PRIVATE_SUB,
  STORE_PROBLEM_SUB,
  STORE_SECRET_FIELD,
} from '../../state/lockText';
import { PlatformContext } from '../../state/platform';
import { createQueryClient } from '../../state/queryClient';
import { appInfo, STORE_NOT_PRIVATE, STORE_PROBLEMS } from '../../test/fixtures';
import { renderScreen, ScreenHost } from '../../test/screens';
import { settleIpc } from '../../test/settle';
import { LockFlow } from './LockFlow';
import { SecurityPage } from './SecurityPage';

afterEach(async () => {
  cleanup();
  await settleIpc();
  // As its siblings that run real plans on the mock (UI verifier minor 6); a test that ends the
  // session (sessionLocked) leaves a fresh one.
  resetOperations();
  resetHeldPlans();
  resetEndedAway();
  resetLifecycle();
  clearMocks();
});

type Invoke = (cmd: string, args?: unknown, options?: unknown) => unknown;
const internals = () =>
  (window as unknown as { __TAURI_INTERNALS__: { invoke: Invoke } }).__TAURI_INTERNALS__;

/** The arguments of every `cmd` sent from now on (a spy over the mock's invoke). */
function sent(cmd: string): unknown[] {
  const at = internals();
  const invoke = at.invoke;
  const seen: unknown[] = [];
  at.invoke = (c, args, options) => {
    if (c === cmd) seen.push(args);
    return invoke(c, args, options);
  };
  return seen;
}

/** What `cmd` answers from now on (a spy over the mock's invoke). */
function answers(cmd: string): unknown[] {
  const at = internals();
  const invoke = at.invoke;
  const seen: unknown[] = [];
  at.invoke = (c, args, options) => {
    const answer = invoke(c, args, options);
    if (c === cmd) {
      Promise.resolve(answer).then(
        (value) => seen.push(value),
        () => {},
      );
    }
    return answer;
  };
  return seen;
}

/** `cmd` refused with `error` from now on (over the mock's invoke). */
function refuse(cmd: string, error: UiError): void {
  const at = internals();
  const invoke = at.invoke;
  at.invoke = (c, args, options) => (c === cmd ? Promise.reject(error) : invoke(c, args, options));
}

/** The plan's title the failure is kept under, as the app says a change's end away from it. */
const STOP_PLAN = 'Stop protecting the target store at ~/.config/apprafter';

/** What the core says when the vault was replaced under a Stop protecting (`lock off`). */
const STORE_CHANGED_CODE = 'apprafter::secrets::store_changed';
const STORE_CHANGED: UiError = {
  code: STORE_CHANGED_CODE,
  message:
    'the vault of the target store at ~/.config/apprafter was replaced while this command ran; nothing was written',
  help: 'Run this command again.',
  causes: [],
  fields: {},
};

/**
 * op_plan_lock_off plans a Stop protecting whose run ends in `error`, its gesture the store's
 * secret (over the mock's invoke).
 */
function stopFails(error: UiError): void {
  const at = internals();
  const invoke = at.invoke;
  at.invoke = (c, args, options) => {
    if (c !== 'op_plan_lock_off') return invoke(c, args, options);
    const plan = mockOps().registerPlan(
      { class: 'destructive', title: STOP_PLAN, changes: [], target: null },
      { end: () => ({ error }) },
      'store_secret',
    );
    const answer: LockOffPlan = { plan, needsKey: false };
    return Promise.resolve(answer);
  };
}

/**
 * op_plan_lock_off plans a Stop protecting whose run completes with `result` — the core's
 * `LockedOff` JSON as the desktop receives it (WI-1017): the real dialog, toast and
 * lock-visibility path, on synthetic values the mock's own store never produces.
 */
function stopEndsWith(result: JsonValue): void {
  const at = internals();
  const invoke = at.invoke;
  at.invoke = (c, args, options) => {
    if (c !== 'op_plan_lock_off') return invoke(c, args, options);
    const plan = mockOps().registerPlan(
      { class: 'destructive', title: STOP_PLAN, changes: [], target: null },
      { end: () => ({ result }) },
      'store_secret',
    );
    const answer: LockOffPlan = { plan, needsKey: false };
    return Promise.resolve(answer);
  };
}

/** The Finish plan's title, as the mock's core names it. */
const FINISH_PLAN = 'Finish protecting the target store at ~/.config/apprafter';

/**
 * op_plan_lock_finish, given both secrets, plans a Finish whose run ends in `error` (over the
 * mock's invoke): the mock's own Finish always completes.
 */
function finishFails(error: UiError): void {
  const at = internals();
  const invoke = at.invoke;
  at.invoke = (c, args, options) => {
    if (c !== 'op_plan_lock_finish') return invoke(c, args, options);
    const plan = mockOps().registerPlan(
      { class: 'bounded', title: FINISH_PLAN, changes: [], target: null },
      { end: () => ({ error }) },
    );
    return Promise.resolve(plan);
  };
}

/** A toasts' clock that never runs: a toast shown stays shown. */
const NEVER: Schedule = () => () => {};

/**
 * The page as the shell hosts it, under the platform gate, on the mock with the store `secrets`;
 * `before` runs on the unlocked mock just before the page renders; `schedule`, the toasts' clock,
 * the test's own where it is given.
 */
async function open(
  secrets: SecretsMode = 'files',
  before: () => void = () => {},
  schedule?: Schedule,
) {
  installMockIpc({ opDelayMs: 0, secrets });
  if (secrets === 'files') await api.unlock();
  else await api.unlockWithPassword(MOCK_STORE_PASSWORD);
  before();
  const appInfos = sent('app_info');
  render(
    <QueryClientProvider client={createQueryClient()}>
      <PlatformGate>
        <ToastProvider {...(schedule !== undefined && { schedule })}>
          <ScreenHost>
            <SecurityPage />
          </ScreenHost>
          <ToastViewport />
        </ToastProvider>
      </PlatformGate>
    </QueryClientProvider>,
  );
  await screen.findByRole('heading', { level: 1, name: 'Security' });
  return { user: userEvent.setup(), appInfos };
}

/** The page's own view: the flows open beside it, never in it. */
const view = () =>
  screen.getByRole('heading', { level: 1, name: 'Security' }).closest('.view') as HTMLElement;

describe('the Security page (WI-476)', () => {
  test('it names the store and every target it covers, the unreadable one too', async () => {
    await open();
    expect(within(view()).getByText('Target store ~/.config/apprafter')).toBeDefined();
    expect(
      await within(view()).findByText('Covers 4 targets: broken, lab, prod-eu, staging'),
    ).toBeDefined();
  });

  test('shown, it reads app_info again, and the focus starts at its title', async () => {
    const { appInfos } = await open();
    // The gate's read, then the page's own.
    await waitFor(() => expect(appInfos.length >= 2).toBe(true));
    const title = screen.getByRole('heading', { level: 1, name: 'Security' });
    expect(document.activeElement === title).toBe(true);
  });

  // Critic code 6: target_list's error at the page's level, not only in StoreScope.
  test('targets that cannot be listed: the page still names the store, and says why', async () => {
    const error: UiError = {
      code: 'apprafter::io',
      message: 'the targets cannot be read',
      help: null,
      causes: [],
      fields: {},
    };
    await open('files', () => refuse('target_list', error));
    expect(within(view()).getByText('Target store ~/.config/apprafter')).toBeDefined();
    expect(await within(view()).findByText('the targets cannot be read')).toBeDefined();
  });

  // Moved from LockSettings.test.tsx ("the section reads lock_info: the limits of this computer").
  test('the page reads lock_info: the limits of this computer', async () => {
    await open();
    expect(await within(view()).findByText(/Yama ptrace_scope is 0/)).toBeDefined();
  });

  // Moved ("Protect runs from Settings, beside it: …"): from the page, beside its view.
  test('Protect runs from the page, over every view: the key saved, then typed back (O12)', async () => {
    const { user } = await open();
    await user.click(within(view()).getByRole('button', { name: ACTION_LABELS.protect }));
    const wizard = await screen.findByRole('dialog', { name: PROTECT_TITLE });
    expect(view().contains(wizard)).toBe(false);
    await user.click(within(wizard).getByRole('button', { name: 'Continue' }));
    await user.type(within(wizard).getByLabelText('Lock password'), MOCK_STORE_PASSWORD);
    await user.type(within(wizard).getByLabelText('Repeat the lock password'), MOCK_STORE_PASSWORD);
    await user.click(within(wizard).getByRole('button', { name: 'Continue' }));
    await user.click(await within(wizard).findByRole('button', { name: 'I saved it' }));
    // Typed from where it was saved: the mock, as Rust, takes it only once told it is saved.
    await user.type(
      within(wizard).getByLabelText('Type the whole recovery key to confirm you saved it'),
      MOCK_RECOVERY_KEY.replace('\n', ' '),
    );
    await user.click(within(wizard).getByRole('button', { name: 'Protect' }));
    expect(
      await screen.findByText('Secrets protected. Unlocking AppRafter now opens them.'),
    ).toBeDefined();
    await waitFor(() =>
      expect(within(view()).queryByRole('button', { name: ACTION_LABELS.stop }) !== null).toBe(
        true,
      ),
    );
  });

  // Moved: nothing is called encrypted that is not (critic B finding 8).
  test.each(STORE_PROBLEMS)(
    "the page says a store that cannot be used, in the core's words: %s",
    async (_state, secrets) => {
      installMockIpc({ opDelayMs: 0 });
      await api.unlock();
      renderScreen(<SecurityPage />, { info: appInfo({ secrets }) });
      expect(await screen.findByText(secrets.problem?.message ?? '?')).toBeDefined();
      expect(screen.getByText(STORE_PROBLEM_SUB)).toBeDefined();
      // protectSub('locked') is the one line of the page that says they are encrypted.
      expect(screen.queryByText(/^Secrets are encrypted/)).toBeNull();
      for (const label of Object.values(ACTION_LABELS)) {
        expect(screen.queryByRole('button', { name: label })).toBeNull();
      }
    },
  );

  // The controller's decision on critic M7 (WI-475): a store other accounts can change is said in
  // the core's words, with the fix, and nothing the core would refuse is offered; it is never
  // called protected, nor in files.
  test.each(STORE_NOT_PRIVATE)(
    'a store other accounts can change, %s: the core’s why and fix, and no Protect, Finish or Stop',
    async (_state, secrets) => {
      installMockIpc({ opDelayMs: 0 });
      await api.unlock();
      renderScreen(<SecurityPage />, { info: appInfo({ secrets }) });
      const panel = await screen.findByRole('alert');
      expect(panel.textContent).toContain(secrets.problem?.message ?? '?');
      expect(panel.textContent).toContain(secrets.problem?.help ?? '?');
      expect(screen.getByText(STORE_NOT_PRIVATE_SUB)).toBeDefined();
      expect(screen.queryByText(STORE_PROBLEM_SUB)).toBeNull();
      expect(screen.queryByText(/^Secrets are (encrypted|in files)/)).toBeNull();
      for (const label of Object.values(ACTION_LABELS)) {
        expect(screen.queryByRole('button', { name: label })).toBeNull();
      }
    },
  );

  test('Stop protecting asks for the store secret, then the store is in files again', async () => {
    const { user } = await open('locked');
    await user.click(await within(view()).findByRole('button', { name: ACTION_LABELS.stop }));
    const confirm = await screen.findByRole('dialog', { name: STOP_TITLE });
    await user.type(within(confirm).getByLabelText(STORE_SECRET_FIELD), MOCK_STORE_PASSWORD);
    await user.click(within(confirm).getByRole('button', { name: 'Stop protecting' }));
    expect(await screen.findByText(STOPPED_TOAST)).toBeDefined();
    await waitFor(() =>
      expect(within(view()).queryByRole('button', { name: ACTION_LABELS.protect }) !== null).toBe(
        true,
      ),
    );
  });

  // D.4a N5 (the owner walk's D-7 (a) at 0.72 s and 1.51 s): Stop protecting had ended, and
  // its toast was still shown when the app locked; after the unlock nothing said it had ended.
  // The toasts' clock never runs here: the lock comes within the toast's time.
  test('D.4a N5: Stop protecting’s toast, still shown when the app locks, is kept for after the unlock', async () => {
    const { user } = await open(
      'locked',
      () => {},
      () => () => {},
    );
    await user.click(await within(view()).findByRole('button', { name: ACTION_LABELS.stop }));
    const confirm = await screen.findByRole('dialog', { name: STOP_TITLE });
    await user.type(within(confirm).getByLabelText(STORE_SECRET_FIELD), MOCK_STORE_PASSWORD);
    await user.click(within(confirm).getByRole('button', { name: 'Stop protecting' }));
    expect(await screen.findByText(STOPPED_TOAST)).toBeDefined();
    expect(endedAwaySnapshot()).toEqual([]);
    act(() => {
      sessionLocked();
    });
    expect(endedAwaySnapshot()).toEqual([{ opId: null, text: STOPPED_TOAST, failed: false }]);
  });

  // WI-1017: the core's optional `setAside`/`orphans` reach the same completion toast — where
  // the preserved copy is, which folder was re-sealed — and ride the same lock-visibility
  // handling. The toasts' clock never runs here, as in N5 above.
  test('WI-1017: a stop that preserved a state file apart and re-sealed an orphan folder says so in its toast', async () => {
    const preserved =
      'the state file of target `prod` did not parse and was renamed to ~/.config/apprafter/targets/prod/state.json.aside: `apprafter import --force --target prod` rebuilds it';
    const orphan =
      'a state folder left by an earlier target remove or rename: ~/.config/apprafter/targets/old — delete it unless a target will use that name';
    const said =
      'Secrets are in files again. ' +
      'The state file of target prod did not parse and was renamed to ~/.config/apprafter/targets/prod/state.json.aside: apprafter import --force --target prod rebuilds it. ' +
      'A state folder left by an earlier target remove or rename: ~/.config/apprafter/targets/old — delete it unless a target will use that name.';
    const { user } = await open(
      'locked',
      () =>
        stopEndsWith({
          store: '~/.config/apprafter',
          notLocked: false,
          backedOut: false,
          tokensKept: [],
          ageKey: null,
          setAside: [preserved],
          orphans: [orphan],
        }),
      () => () => {},
    );
    await user.click(await within(view()).findByRole('button', { name: ACTION_LABELS.stop }));
    const confirm = await screen.findByRole('dialog', { name: STOP_TITLE });
    await user.type(within(confirm).getByLabelText(STORE_SECRET_FIELD), MOCK_STORE_PASSWORD);
    await user.click(within(confirm).getByRole('button', { name: 'Stop protecting' }));
    // The completion names the notices, in plain text, and never says the preserved file's
    // contents came back: it was renamed aside, not restored.
    const toast = await screen.findByText(said);
    expect(toast.textContent).toContain('did not parse and was renamed to');
    expect(toast.textContent).not.toContain('`');
    expect(toast.textContent).not.toMatch(/restored|recovered/);
    // The notices ride the kept-away toast: still shown when the app locks, kept whole.
    act(() => {
      sessionLocked();
    });
    expect(endedAwaySnapshot()).toEqual([{ opId: null, text: said, failed: false }]);
  });

  // WI-1017: notice data that is not a line is dropped — no crash, no arbitrary object shown.
  test('WI-1017: malformed notice data is dropped, and the ordinary completion still stands', async () => {
    const { user } = await open(
      'locked',
      () =>
        stopEndsWith({
          store: '~/.config/apprafter',
          notLocked: false,
          backedOut: false,
          tokensKept: [],
          ageKey: null,
          setAside: [
            42,
            { where: '/etc/passwd' },
            null,
            ['nested'],
            'a state file in a folder no target uses did not parse and was renamed to ~/.config/apprafter/targets/broken/state.json.aside',
          ],
          orphans: { notAnArray: true },
        }),
      () => () => {},
    );
    await user.click(await within(view()).findByRole('button', { name: ACTION_LABELS.stop }));
    const confirm = await screen.findByRole('dialog', { name: STOP_TITLE });
    await user.type(within(confirm).getByLabelText(STORE_SECRET_FIELD), MOCK_STORE_PASSWORD);
    await user.click(within(confirm).getByRole('button', { name: 'Stop protecting' }));
    const toast = await screen.findByText(
      'Secrets are in files again. A state file in a folder no target uses did not parse and was renamed to ~/.config/apprafter/targets/broken/state.json.aside.',
    );
    expect(toast.textContent).not.toContain('[object');
    expect(toast.textContent).not.toContain('/etc/passwd');
    expect(toast.textContent).not.toContain('42');
    expect(toast.textContent).not.toContain('nested');
  });

  // WI-483 (from N5): a lock flow's failure is not a toast but an ErrorPanel in its overlay, and
  // the lock unmounts it with the shell. Still shown when the app locks, it is kept for after the
  // unlock in its plan's words, with its code. The toasts' clock never runs here.
  test('WI-483: Stop protecting’s failure, still shown when the app locks, is kept with its code', async () => {
    const { user } = await open(
      'locked',
      () => stopFails(STORE_CHANGED),
      () => () => {},
    );
    await user.click(await within(view()).findByRole('button', { name: ACTION_LABELS.stop }));
    const confirm = await screen.findByRole('dialog', { name: STOP_TITLE });
    await user.type(within(confirm).getByLabelText(STORE_SECRET_FIELD), MOCK_STORE_PASSWORD);
    await user.click(within(confirm).getByRole('button', { name: 'Stop protecting' }));
    // Said in the flow's own overlay, in the confirm's place.
    const said = await screen.findByText(STORE_CHANGED.message);
    expect(said.closest('[role="dialog"]')?.textContent).toContain(STOP_TITLE);
    expect(endedAwaySnapshot()).toEqual([]);
    act(() => {
      sessionLocked();
    });
    expect(endedAwaySnapshot()).toEqual([
      {
        opId: null,
        text: `${STOP_PLAN} failed: ${STORE_CHANGED.message}`,
        failed: true,
        code: STORE_CHANGED_CODE,
      },
    ]);
  });

  test('WI-483: a Stop protecting refused before it ran is not kept: nothing changed', async () => {
    const { user } = await open('locked', () => refuse('op_plan_lock_off', STORE_CHANGED));
    await user.click(await within(view()).findByRole('button', { name: ACTION_LABELS.stop }));
    const shown = await screen.findByRole('dialog', { name: STOP_TITLE });
    expect((await within(shown).findByRole('alert')).textContent).toContain(STORE_CHANGED.message);
    act(() => {
      sessionLocked();
    });
    expect(endedAwaySnapshot()).toEqual([]);
  });

  test('WI-483: Stop protecting’s failure closed before the lock is not kept', async () => {
    const { user } = await open('locked', () => stopFails(STORE_CHANGED));
    await user.click(await within(view()).findByRole('button', { name: ACTION_LABELS.stop }));
    const confirm = await screen.findByRole('dialog', { name: STOP_TITLE });
    await user.type(within(confirm).getByLabelText(STORE_SECRET_FIELD), MOCK_STORE_PASSWORD);
    await user.click(within(confirm).getByRole('button', { name: 'Stop protecting' }));
    expect(await screen.findByText(STORE_CHANGED.message)).toBeDefined();
    await user.click(
      within(screen.getByRole('dialog', { name: STOP_TITLE })).getByRole('button', {
        name: 'Close',
      }),
    );
    await waitFor(() =>
      expect(screen.queryByRole('dialog', { name: STOP_TITLE }) === null).toBe(true),
    );
    act(() => {
      sessionLocked();
    });
    expect(endedAwaySnapshot()).toEqual([]);
  });

  // WI-484 (WI-483's concern 2; the controller's decision): Finish said its failure in a 3.4 s
  // toast, without its help. It says it as Stop protecting does now: in the flow's own overlay,
  // with its message, help and code, until it is closed, and kept for after the unlock when a lock
  // comes while it shows.
  async function finishThatFails() {
    const { user } = await open('locking', () => finishFails(STORE_CHANGED), NEVER);
    await user.click(await within(view()).findByRole('button', { name: ACTION_LABELS.finish }));
    const form = await screen.findByRole('dialog', { name: FINISH_TITLE });
    await user.type(within(form).getByLabelText('Lock password'), MOCK_STORE_PASSWORD);
    // Its key's groups alone: the plan's run is what fails here, whatever opened it.
    await user.type(within(form).getByLabelText('Recovery key'), 'QQQSY-QCYQ5');
    await user.click(within(form).getByRole('button', { name: 'Continue' }));
    await user.click(await screen.findByRole('button', { name: 'Finish' }));
    // Finish replaces the confirmation dialog with a failure dialog of the same name.
    // Look up the current dialog on each retry instead of waiting in the detached form.
    const panel = await waitFor(() =>
      within(screen.getByRole('dialog', { name: FINISH_TITLE })).getByRole('alert'),
    );
    return { user, panel };
  }

  test('WI-484: Finish’s failure is said in its overlay, with its help and code, and kept when the app locks', async () => {
    const { panel } = await finishThatFails();
    expect(view().contains(panel)).toBe(false);
    expect(panel.textContent).toContain(STORE_CHANGED.message);
    expect(panel.textContent).toContain(STORE_CHANGED.help ?? '?');
    expect(panel.textContent).toContain(STORE_CHANGED_CODE);
    expect(screen.getByRole('status').textContent).toBe('');
    expect(endedAwaySnapshot()).toEqual([]);
    act(() => {
      sessionLocked();
    });
    expect(endedAwaySnapshot()).toEqual([
      {
        opId: null,
        text: `${FINISH_PLAN} failed: ${STORE_CHANGED.message}`,
        failed: true,
        code: STORE_CHANGED_CODE,
      },
    ]);
  });

  test('WI-484: Finish’s failure closed before the lock is not kept', async () => {
    const { user } = await finishThatFails();
    await user.click(
      within(screen.getByRole('dialog', { name: FINISH_TITLE })).getByRole('button', {
        name: 'Close',
      }),
    );
    await waitFor(() =>
      expect(screen.queryByRole('dialog', { name: FINISH_TITLE }) === null).toBe(true),
    );
    act(() => {
      sessionLocked();
    });
    expect(endedAwaySnapshot()).toEqual([]);
  });

  test('Stop protecting an interrupted Protect backs it out, and the toast says so (UI verifier M3)', async () => {
    const { user } = await open('locking');
    await user.click(await within(view()).findByRole('button', { name: ACTION_LABELS.stop }));
    const confirm = await screen.findByRole('dialog', { name: STOP_TITLE });
    await user.type(within(confirm).getByLabelText(STORE_SECRET_FIELD), MOCK_STORE_PASSWORD);
    await user.click(within(confirm).getByRole('button', { name: 'Stop protecting' }));
    expect(await screen.findByText(BACKED_OUT_TOAST)).toBeDefined();
    expect(screen.queryByText(STOPPED_TOAST)).toBeNull();
  });

  // Critic code 7: the plan is held by the flow's own overlay now, not by Settings' scope. The
  // confirm's Cancel discards it itself and releases the hold, so the overlay's close, which
  // ends that scope, discards nothing twice.
  test('Cancel on Stop protecting discards its plan once, and the overlay goes with it', async () => {
    const { user } = await open('locked');
    const planned = answers('op_plan_lock_off');
    const discarded = sent('op_discard');
    await user.click(await within(view()).findByRole('button', { name: ACTION_LABELS.stop }));
    const confirm = await screen.findByRole('dialog', { name: STOP_TITLE });
    await user.click(within(confirm).getByRole('button', { name: 'Cancel' }));
    await waitFor(() =>
      expect(screen.queryByRole('dialog', { name: STOP_TITLE }) === null).toBe(true),
    );
    await settleIpc();
    expect(discarded).toEqual([{ opId: (planned[0] as LockOffPlan).plan.opId }]);
  });

  // The lock ends the session's scopes, the overlay's under it: the plan goes, never run.
  test('a lock while Stop protecting waits discards its plan, unrun', async () => {
    const { user } = await open('locked');
    const planned = answers('op_plan_lock_off');
    const discarded = sent('op_discard');
    await user.click(await within(view()).findByRole('button', { name: ACTION_LABELS.stop }));
    await screen.findByRole('dialog', { name: STOP_TITLE });
    expect(discarded).toEqual([]);
    act(() => {
      sessionLocked();
    });
    await waitFor(() => expect(discarded.length === 1).toBe(true));
    expect(discarded).toEqual([{ opId: (planned[0] as LockOffPlan).plan.opId }]);
    expect(screen.queryByRole('dialog', { name: STOP_TITLE }) === null).toBe(true);
  });

  test('an interrupted Protect finishes with both secrets; an interrupted Stop with its confirm', async () => {
    let { user } = await open('locking');
    await user.click(await within(view()).findByRole('button', { name: ACTION_LABELS.finish }));
    expect(await screen.findByRole('dialog', { name: FINISH_TITLE })).toBeDefined();
    cleanup();
    await settleIpc();
    clearMocks();
    ({ user } = await open('unlocking'));
    await user.click(await within(view()).findByRole('button', { name: ACTION_LABELS.finish }));
    expect(await screen.findByRole('dialog', { name: STOP_FINISH_TITLE })).toBeDefined();
  });

  test('an interrupted Protect that wrote no vault starts over, its old key void', async () => {
    installMockIpc({ opDelayMs: 0 });
    await api.unlock();
    const info = appInfo({
      secrets: {
        mode: 'locking',
        slots: [],
        protected: false,
        store: '~/.config/apprafter',
        problem: null,
        helloHere: false,
        onlyRecoveryHere: false,
        rotationRunning: false,
      },
    });
    render(
      <QueryClientProvider client={createQueryClient()}>
        <PlatformContext value={info}>
          <ToastProvider>
            <LockFlow action="finish" onClose={mock()} />
          </ToastProvider>
        </PlatformContext>
      </QueryClientProvider>,
    );
    expect(await screen.findByRole('dialog', { name: PROTECT_TITLE })).toBeDefined();
    expect(screen.getByText(RESTART_NOTE)).toBeDefined();
  });
});
