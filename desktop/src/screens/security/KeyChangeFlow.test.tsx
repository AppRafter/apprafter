// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The key change from the Security page end to end on the mock IPC and with refused plans.
import { afterEach, describe, expect, mock, test } from 'bun:test';
import { QueryClientProvider } from '@tanstack/react-query';
import { clearMocks } from '@tauri-apps/api/mocks';
import { cleanup, render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { type Schedule, ToastProvider, ToastViewport } from '../../components/Toast';
import * as api from '../../ipc/api';
import { resetEndedAway } from '../../ipc/away';
import { CORE_ERROR_CODES } from '../../ipc/generated/core-errors';
import type { OpSummary } from '../../ipc/generated/OpSummary';
import type { RotatePlan } from '../../ipc/generated/RotatePlan';
import { resetHeldPlans } from '../../ipc/heldPlans';
import { resetLifecycle } from '../../ipc/lifecycle';
import { installMockIpc, type MockOptions } from '../../ipc/mock';
import { MOCK_RECOVERY_KEY, MOCK_STORE_PASSWORD } from '../../ipc/mock/lock';
import { resetOperations } from '../../ipc/operations';
import { PlatformGate } from '../../shell/PlatformGate';
import {
  BACK_TO_SECURITY,
  DONE,
  FINISH_INTERRUPTED,
  FINISH_KEY_CHANGE,
  FINISH_NOT_YET,
  FINISH_WHAT,
  KEEP_PREVIOUS_RECOVERY_KEY,
  KEY_CHANGE_RUNNING,
  KEY_CHANGE_STOPPED,
  MAKE_NEW_KEY,
  NEW_PASSWORD_FIELD,
  NEW_RECOVERY_KEY,
  NEW_REPEAT_FIELD,
  NOT_YET_CHANGED,
  NOTHING_TO_FINISH_NOW,
  OPEN_LABEL,
  REPLACE_KEYS,
  RETURN_TO_FILES,
  waitForLine,
} from '../../state/keyChangeText';
import {
  ACTION_LABELS,
  CONFIRM_FIELD,
  protectSub,
  STOP_TITLE,
  STOPPED_TOAST,
  STORE_SECRET_FIELD,
} from '../../state/lockText';
import { createQueryClient } from '../../state/queryClient';
import { installHarness, uiError } from '../../test/ipc';
import { renderScreen, ScreenHost } from '../../test/screens';
import { settleIpc, until } from '../../test/settle';
import { KeyChangeFlow } from './KeyChangeFlow';
import { SecurityPage } from './SecurityPage';

afterEach(async () => {
  cleanup();
  await settleIpc();
  resetOperations();
  resetHeldPlans();
  resetEndedAway();
  resetLifecycle();
  clearMocks();
});

const OPENER = 'Lock password or recovery key';
const NEVER: Schedule = () => () => {};
type Invoke = (cmd: string, args?: unknown, options?: unknown) => unknown;

function listsRunning(title: string): void {
  const at = (window as unknown as { __TAURI_INTERNALS__: { invoke: Invoke } }).__TAURI_INTERNALS__;
  const invoke = at.invoke;
  const running: OpSummary = {
    opId: 9_999,
    title,
    target: 'prod',
    state: 'running',
    startedAtMs: 1,
  };
  at.invoke = (c, args, options) =>
    c === 'op_list' ? Promise.resolve([running]) : invoke(c, args, options);
}

async function mount(options: MockOptions, before: () => void = () => {}) {
  installMockIpc({ opDelayMs: 0, ...options });
  await api.unlockWithPassword(MOCK_STORE_PASSWORD);
  before();
  render(
    <QueryClientProvider client={createQueryClient()}>
      <PlatformGate>
        <ToastProvider schedule={NEVER}>
          <ScreenHost>
            <SecurityPage />
          </ScreenHost>
          <ToastViewport />
        </ToastProvider>
      </PlatformGate>
    </QueryClientProvider>,
  );
  await until(
    'the Security page',
    () => screen.queryByRole('heading', { level: 1, name: 'Security' }) !== null,
  );
  return userEvent.setup();
}

const view = () =>
  screen.getByRole('heading', { level: 1, name: 'Security' }).closest('.view') as HTMLElement;
const pageButton = (name: string) => within(view()).queryByRole('button', { name });
async function inView(name: string) {
  await until(name, () => pageButton(name) !== null);
  return pageButton(name) as HTMLElement;
}
async function dialogNamed(name: string) {
  await until(name, () => screen.queryByRole('dialog', { name }) !== null);
  return screen.getByRole('dialog', { name });
}
async function shownIn(where: HTMLElement, text: string) {
  await until(text, () => within(where).queryByText(text) !== null);
}
async function fieldIn(where: HTMLElement, label: string) {
  await until(label, () => within(where).queryByLabelText(label) !== null);
  return within(where).getByLabelText(label);
}

describe('the key change from the Security page', () => {
  test('Replace keys from the page: every way in first, one secret, a new lock password, a new recovery key typed back, Done', async () => {
    const user = await mount({ secrets: 'locked' });
    await user.click(await inView(REPLACE_KEYS));
    const dialog = await dialogNamed('Change lock password and keys');
    expect(view().contains(dialog)).toBe(false);
    expect(
      within(dialog).getByText(
        /^Lock password \([0-9a-f]{8}\) — replaced: you set a new lock password$/,
      ),
    ).toBeDefined();
    expect(
      within(dialog).getByText(/^Recovery key \([0-9a-f]{8}\) — kept if you open the store/),
    ).toBeDefined();
    expect(dialog.querySelectorAll('input')).toHaveLength(0);
    await user.click(within(dialog).getByRole('button', { name: 'Continue' }));
    await user.type(await fieldIn(dialog, OPENER), MOCK_STORE_PASSWORD);
    await user.click(within(dialog).getByRole('button', { name: OPEN_LABEL }));
    await user.type(await fieldIn(dialog, NEW_PASSWORD_FIELD), 'another long lock password');
    await user.type(within(dialog).getByLabelText(NEW_REPEAT_FIELD), 'another long lock password');
    await user.click(within(dialog).getByRole('button', { name: 'Continue' }));
    await until(
      MAKE_NEW_KEY,
      () => within(dialog).queryByRole('button', { name: MAKE_NEW_KEY }) !== null,
    );
    await user.click(within(dialog).getByRole('button', { name: MAKE_NEW_KEY }));
    await until(
      'the new key',
      () => within(dialog).queryByRole('button', { name: 'I saved it' }) !== null,
    );
    await user.click(within(dialog).getByRole('button', { name: 'I saved it' }));
    await user.type(await fieldIn(dialog, CONFIRM_FIELD), MOCK_RECOVERY_KEY.replace('\n', ' '));
    await user.click(within(dialog).getByRole('button', { name: 'Continue' }));
    await shownIn(dialog, NOT_YET_CHANGED);
    await user.click(within(dialog).getByRole('button', { name: 'Replace keys' }));
    await shownIn(dialog, DONE);
    expect(within(dialog).getByText(KEEP_PREVIOUS_RECOVERY_KEY)).toBeDefined();
    await user.click(within(dialog).getByRole('button', { name: BACK_TO_SECURITY }));
    await until('the dialog closed', () => screen.queryByRole('dialog') === null);
    expect(within(view()).getByText(protectSub('locked'))).toBeDefined();
  });

  test('New recovery key from the page: the lock password that opened it is kept, the new key typed back', async () => {
    const user = await mount({ secrets: 'locked' });
    await user.click(await inView(NEW_RECOVERY_KEY));
    const dialog = await dialogNamed('New recovery key');
    expect(
      within(dialog).getByText(
        /^Lock password \([0-9a-f]{8}\) — kept if you open the store with it now, or type it when asked; dropped only if you choose Drop it$/,
      ),
    ).toBeDefined();
    expect(
      within(dialog).getByText(
        /^Recovery key \([0-9a-f]{8}\) — replaced: a new recovery key, shown once and typed back$/,
      ),
    ).toBeDefined();
    await user.click(within(dialog).getByRole('button', { name: 'Continue' }));
    await user.type(await fieldIn(dialog, OPENER), MOCK_STORE_PASSWORD);
    await user.click(within(dialog).getByRole('button', { name: OPEN_LABEL }));
    await until(
      'the new key',
      () => within(dialog).queryByRole('button', { name: 'I saved it' }) !== null,
    );
    await user.click(within(dialog).getByRole('button', { name: 'I saved it' }));
    await user.type(await fieldIn(dialog, CONFIRM_FIELD), MOCK_RECOVERY_KEY.replace('\n', ' '));
    await user.click(within(dialog).getByRole('button', { name: 'Continue' }));
    await shownIn(dialog, NOT_YET_CHANGED);
    await user.click(within(dialog).getByRole('button', { name: 'Replace keys' }));
    await shownIn(dialog, DONE);
  });

  test('a key change that did not finish: the panel, Finish with one secret, and the store is locked again', async () => {
    const user = await mount({ secrets: 'rotating' });
    await until(KEY_CHANGE_STOPPED, () => within(view()).queryByText(KEY_CHANGE_STOPPED) !== null);
    expect(pageButton(REPLACE_KEYS)).toBeNull();
    await user.click(await inView(FINISH_KEY_CHANGE));
    const dialog = await dialogNamed('Finish the key change');
    expect(within(dialog).getByText(FINISH_INTERRUPTED)).toBeDefined();
    await user.click(within(dialog).getByRole('button', { name: 'Continue' }));
    await user.type(await fieldIn(dialog, OPENER), MOCK_STORE_PASSWORD);
    await user.click(within(dialog).getByRole('button', { name: OPEN_LABEL }));
    await shownIn(dialog, FINISH_NOT_YET);
    await user.click(within(dialog).getByRole('button', { name: 'Finish' }));
    await shownIn(dialog, FINISH_WHAT.finished);
    await user.click(within(dialog).getByRole('button', { name: BACK_TO_SECURITY }));
    await until('locked again', () => within(view()).queryByText(protectSub('locked')) !== null);
    expect(await inView(REPLACE_KEYS)).toBeDefined();
  });

  test('Return to files from the panel is Stop protecting, with the store secret', async () => {
    const user = await mount({ secrets: 'rotating' });
    await user.click(await inView(RETURN_TO_FILES));
    const confirm = await dialogNamed(STOP_TITLE);
    await user.type(within(confirm).getByLabelText(STORE_SECRET_FIELD), MOCK_STORE_PASSWORD);
    await user.click(within(confirm).getByRole('button', { name: 'Stop protecting' }));
    await until(STOPPED_TOAST, () => screen.queryByText(STOPPED_TOAST) !== null);
    expect(await inView(ACTION_LABELS.protect)).toBeDefined();
  });

  test('a key change another AppRafter process runs: the panel says so, with no Finish and no Return to files', async () => {
    await mount({ secrets: 'rotating', rotation: 'running' });
    await until(KEY_CHANGE_RUNNING, () => within(view()).queryByText(KEY_CHANGE_RUNNING) !== null);
    expect(pageButton(FINISH_KEY_CHANGE)).toBeNull();
    expect(pageButton(RETURN_TO_FILES)).toBeNull();
    expect(within(view()).queryByText(KEY_CHANGE_STOPPED)).toBeNull();
  });

  test('the key buttons wait for an operation the app runs, read from op_list when the page opens', async () => {
    await mount({ secrets: 'locked' }, () => listsRunning('Renew the token of prod'));
    const wait = waitForLine('Renew the token of prod');
    await until(wait, () => within(view()).queryByText(wait) !== null);
    expect((pageButton(REPLACE_KEYS) as HTMLButtonElement).disabled).toBe(true);
    expect((pageButton(NEW_RECOVERY_KEY) as HTMLButtonElement).disabled).toBe(true);
  });
});

describe('a plan the core refuses', () => {
  test("is said in the overlay's place, in the core's words", async () => {
    const h = installHarness();
    const running = uiError(
      CORE_ERROR_CODES.SECRETS_KEY_CHANGE_RUNNING,
      'a key change of the target store at ~/.config/apprafter is running in another AppRafter process — try again when it ends',
      { store: '~/.config/apprafter' },
    );
    h.answer('op_plan_rekey', () => Promise.reject(running));
    const onClose = mock();
    renderScreen(<KeyChangeFlow action="rekey" onClose={onClose} />);
    await until('the refusal', () => screen.queryByText(running.message) !== null);
    expect(screen.getByRole('dialog', { name: 'Replace keys' })).toBeDefined();
    expect(h.of('op_plan_rekey')).toHaveLength(1);
  });

  test('Finish on a store whose key change ended meanwhile: nothing to finish, the plan discarded', async () => {
    const h = installHarness();
    const rekey: RotatePlan = {
      plan: {
        opId: 41,
        class: 'bounded',
        title: 'Replace the keys of the target store at ~/.config/apprafter',
        changes: [],
        target: null,
        expiresAtMs: 600_000,
        gesture: 'none',
      },
      kind: 'rekey',
      finishing: false,
      interrupted: false,
      rows: [],
      storeKey: { caches: 0, targets: 0, orphans: 0 },
      newLockPassword: false,
    };
    h.answer('op_plan_rekey', () => rekey);
    renderScreen(<KeyChangeFlow action="finish" onClose={mock()} />);
    await until('nothing to finish', () => screen.queryByText(NOTHING_TO_FINISH_NOW) !== null);
    await until('the discard', () => h.of('op_discard').length === 1);
    expect(h.of('op_discard')[0]?.args).toEqual({ opId: 41 });
    expect(screen.getByRole('dialog', { name: 'Finish the key change' })).toBeDefined();
    expect(screen.queryByRole('dialog', { name: 'Replace keys' })).toBeNull();
  });
});
