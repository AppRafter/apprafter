// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Replace keys… and New recovery key…: every step waits for what it drives as an event, never for a time.
import { afterEach, beforeEach, describe, expect, mock, test } from 'bun:test';
import { clearMocks } from '@tauri-apps/api/mocks';
import { act, cleanup, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import type { Schedule } from '../../components/Toast';
import { endedAwaySnapshot, resetEndedAway } from '../../ipc/away';
import { DESKTOP_ERROR_CODES } from '../../ipc/generated/errors';
import type { KeyChangeFinished } from '../../ipc/generated/KeyChangeFinished';
import type { KeysRotated } from '../../ipc/generated/KeysRotated';
import type { LockSlotKind } from '../../ipc/generated/LockSlotKind';
import type { OpEvent } from '../../ipc/generated/OpEvent';
import type { OpId } from '../../ipc/generated/OpId';
import type { PasswordAdvice } from '../../ipc/generated/PasswordAdvice';
import type { RotateAgain } from '../../ipc/generated/RotateAgain';
import type { RotateAnswered } from '../../ipc/generated/RotateAnswered';
import type { RotatePlan } from '../../ipc/generated/RotatePlan';
import type { RotateQuestionView } from '../../ipc/generated/RotateQuestionView';
import type { SlotRef } from '../../ipc/generated/SlotRef';
import { resetHeldPlans } from '../../ipc/heldPlans';
import { resetLifecycle, sessionLocked } from '../../ipc/lifecycle';
import { resetOperations } from '../../ipc/operations';
import {
  ACCOUNT_PASSWORD_MANAGES,
  BACK_TO_SECURITY,
  CONFIRM_HELLO_HERE,
  DONE,
  DROP_CONFIRM,
  DROP_IT,
  derivationsLine,
  dropConfirm,
  FINISH_INTERRUPTED,
  FINISH_NOT_YET,
  FINISH_WHAT,
  KEEP_EMPTY,
  KEEP_IT,
  KEEP_PREVIOUS_RECOVERY_KEY,
  KEEP_RECOVERY_FIELD,
  KEY_CHANGE_CANCELLED,
  KEY_CHANGE_LEAVES,
  type KeyChangeAction,
  MAKE_NEW_KEY,
  NEW_KEY_NOT_VALID,
  NEW_KEY_VALID_WHEN_DONE,
  NEW_PASSWORD_FIELD,
  NEW_REPEAT_FIELD,
  NOT_YET_CHANGED,
  newKeyIdLine,
  notTheSecret,
  ONLY_RECOVERY_AFTER_DROP,
  OPEN_LABEL,
  PREVIOUS_SECRETS_MAY_OPEN,
  RECOVERY_WRONG,
  VAULT_KEY_LINE,
} from '../../state/keyChangeText';
import { CONFIRM_FIELD, COPIED, COPY_GONE, COPY_LABEL, RECOVERY_TITLE } from '../../state/lockText';
import {
  cancelled,
  completed,
  failed,
  type Harness,
  installHarness,
  stage,
  uiError,
} from '../../test/ipc';
import { renderScreen } from '../../test/screens';
import { settleIpc, until } from '../../test/settle';
import { DROP_WORD, keyChangeCancellableAt, RotateDialog } from './RotateDialog';

const NEVER: Schedule = () => () => {};

let h: Harness;
beforeEach(() => {
  h = installHarness();
});
afterEach(async () => {
  cleanup();
  await settleIpc();
  resetOperations();
  resetHeldPlans();
  resetEndedAway();
  resetLifecycle();
  clearMocks();
});

const KEY =
  'APPRAFTER-RECOVERY-KEY-1\nQQQSY-QCYQ5-RQWZQ-FPG9S-CRGWP-UGPZY-SNZS2-3V9CC-RYDPK-8QARC-0SY3K-4UK';
const TYPED_BACK = KEY.replace('\n', ' ');
const NEW_SLOT = '7e8f90a1b2c3d4e5f60718293a4b5c6d';
const SLOTS: readonly LockSlotKind[] = ['os_password', 'password', 'recovery_key'];
const OPENER = 'Account password, lock password or recovery key';
const PLAN_TITLE = 'Replace the keys of the target store at ~/.config/apprafter';

const ACCOUNT: SlotRef = {
  id: '5e6f7a8b00112233445566778899aabb',
  kind: 'os_password',
  label: 'account password of rem on laptop',
};
const OTHER: SlotRef = {
  id: '1a2b3c4d00112233445566778899aabb',
  kind: 'os_password',
  label: 'account password of rem on desk',
};
const PASSWORD: SlotRef = {
  id: '9c0d1e2f00112233445566778899aabb',
  kind: 'password',
  label: 'lock password',
};
const RECOVERY: SlotRef = {
  id: '3a4b5c6d00112233445566778899aabb',
  kind: 'recovery_key',
  label: 'recovery key',
};
const HELLO: SlotRef = {
  id: '6b7c8d9e00112233445566778899aabb',
  kind: 'windows_hello',
  label: 'Windows Hello on DESK-1',
};

const NEW_PASSWORD_Q: RotateQuestionView = { kind: 'new_lock_password' };
const KEEP_RECOVERY_Q: RotateQuestionView = { kind: 'keep_recovery_key', slot: RECOVERY };
const NEW_KEY_Q: RotateQuestionView = {
  kind: 'new_recovery_key',
  newKey: { recoveryKey: KEY, slotId: NEW_SLOT },
};
const KEEP_ACCOUNT_Q: RotateQuestionView = {
  kind: 'keep',
  slot: ACCOUNT,
  onlyRecoveryAfterDrop: true,
};
const HELLO_Q: RotateQuestionView = {
  kind: 'confirm_hello',
  slot: HELLO,
  onlyRecoveryAfterDrop: false,
};

const taken = (
  next: RotateQuestionView | null,
  advice: PasswordAdvice | null = null,
): RotateAnswered => ({
  kind: 'taken',
  advice,
  next,
});
const again = (why: RotateAgain): RotateAnswered => ({ kind: 'again', why });

const ROTATED: KeysRotated = {
  store: '~/.config/apprafter',
  storeId: '3f9c0a1b7d2e4c56',
  kind: 'rekey',
  vaultId: 'b'.repeat(32),
  openedWith: ACCOUNT,
  kept: [ACCOUNT],
  replaced: [PASSWORD, RECOVERY],
  added: [
    { id: '5f60718200112233445566778899aabb', kind: 'password', label: 'lock password' },
    { id: NEW_SLOT, kind: 'recovery_key', label: 'recovery key' },
  ],
  dropped: [{ slot: OTHER, why: 'other_computer' }],
  cachesResealed: 4,
  cachesLeft: [],
  orphans: [],
  setAside: [],
  helloKeys: [],
};

const FINISHED: KeyChangeFinished = {
  store: '~/.config/apprafter',
  storeId: '3f9c0a1b7d2e4c56',
  what: 'finished',
  vaultId: 'd'.repeat(32),
  openedWith: RECOVERY,
  cachesResealed: 1,
  cachesLeft: [],
  orphans: [],
  setAside: [],
  helloKeys: [],
};

const STAGES: readonly OpEvent[] = [
  stage(1, 6, 'Marking the key change'),
  stage(2, 6, 'Writing the new vault'),
  stage(3, 6, 'Re-encrypting cached secrets'),
  stage(4, 6, 'Retiring the old store key'),
  stage(5, 6, 'Handing over Windows Hello keys of the ways in dropped'),
  stage(6, 6, 'Finishing'),
];

function planOf(opId: OpId, more: Partial<RotatePlan> = {}): RotatePlan {
  return {
    plan: {
      opId,
      class: 'bounded',
      title: PLAN_TITLE,
      changes: [
        {
          kind: 'Vault',
          object: '~/.config/apprafter/vault',
          action: 'replace',
          detail: 'a new vault key, vault id and store key',
        },
      ],
      target: null,
      expiresAtMs: Date.now() + 600_000,
      gesture: 'store_secret',
    },
    kind: 'rekey',
    finishing: false,
    interrupted: false,
    rows: [
      { slot: ACCOUNT, fate: { fate: 'kept_if_given' } },
      { slot: OTHER, fate: { fate: 'dropped', why: 'other_computer' } },
      { slot: PASSWORD, fate: { fate: 'replaced' } },
      { slot: RECOVERY, fate: { fate: 'kept_or_new' } },
    ],
    storeKey: { caches: 2, targets: 1, orphans: 0 },
    newLockPassword: true,
    ...more,
  };
}

interface MountOptions {
  readonly plan?: RotatePlan;
  readonly opened?: KeyChangeAction;
  readonly open?: (opId: OpId, typed: string) => Promise<RotateQuestionView | null>;
  readonly answer?: (opId: OpId, typed: string) => Promise<RotateAnswered>;
  readonly copyKey?: (opId: OpId) => Promise<void>;
  readonly keySaved?: (opId: OpId) => Promise<void>;
}

function mount(opts: MountOptions = {}) {
  const plan = opts.plan ?? planOf(11);
  const open = mock(opts.open ?? (async () => NEW_PASSWORD_Q));
  const answer = mock(opts.answer ?? (async () => taken(null)));
  const copyKey = mock(opts.copyKey ?? (async () => {}));
  const keySaved = mock(opts.keySaved ?? (async () => {}));
  const onDone = mock();
  const onClose = mock();
  renderScreen(
    <RotateDialog
      opened={opts.opened ?? 'rekey'}
      store="~/.config/apprafter"
      slots={SLOTS}
      plan={plan}
      open={open}
      answer={answer}
      copyKey={copyKey}
      keySaved={keySaved}
      onDone={onDone}
      onClose={onClose}
    />,
    { schedule: NEVER },
  );
  return {
    user: userEvent.setup(),
    plan,
    open,
    answer,
    copyKey,
    keySaved,
    onDone,
    onClose,
    dialog: screen.getByRole('dialog'),
  };
}

const button = (where: HTMLElement, name: string) => within(where).getByRole('button', { name });
const field = (where: HTMLElement, label: string) => within(where).getByLabelText(label);

describe('RotateDialog', () => {
  test('shows every way in and O-b8 cost before any secret, with zero inputs', () => {
    const { dialog } = mount();
    expect(dialog.querySelectorAll('input')).toHaveLength(0);
    expect(within(dialog).getByText(VAULT_KEY_LINE)).toBeDefined();
    expect(within(dialog).getByText(derivationsLine(7))).toBeDefined();
    expect(within(dialog).getByText(ACCOUNT_PASSWORD_MANAGES)).toBeDefined();
    expect(within(dialog).getByText(KEY_CHANGE_LEAVES)).toBeDefined();
  });

  test('one secret of the store opens it: wrong secret names store kinds and clears typed input', async () => {
    let calls = 0;
    const { user, dialog } = mount({
      open: async () => {
        calls += 1;
        if (calls === 1) {
          return Promise.reject(
            uiError(DESKTOP_ERROR_CODES.AUTH_FAILED, 'authentication failed', { exhausted: false }),
          );
        }
        return NEW_PASSWORD_Q;
      },
    });
    await user.click(button(dialog, 'Continue'));
    await user.type(field(dialog, OPENER), 'bad secret');
    await user.click(button(dialog, OPEN_LABEL));
    await until(
      'wrong secret alert',
      () => within(dialog).queryByText(notTheSecret(SLOTS)) !== null,
    );
    expect((field(dialog, OPENER) as HTMLInputElement).value).toBe('');
    await user.type(field(dialog, OPENER), 'good secret');
    await user.click(button(dialog, OPEN_LABEL));
    await until(
      'new password step',
      () => within(dialog).queryByLabelText(NEW_PASSWORD_FIELD) !== null,
    );
  });

  test('Replace keys end to end: new password, new recovery key copied/saved/confirmed, and Done', async () => {
    const replies = [taken(KEEP_RECOVERY_Q), taken(NEW_KEY_Q), taken(null)];
    const opId = h.newOperation([...STAGES, completed(ROTATED)]);
    const m = mount({
      plan: planOf(opId),
      answer: async () => replies.shift() ?? taken(null),
    });
    const { user, dialog } = m;
    await user.click(button(dialog, 'Continue'));
    await user.type(field(dialog, OPENER), 'open secret');
    await user.click(button(dialog, OPEN_LABEL));
    await until(
      'new password step',
      () => within(dialog).queryByLabelText(NEW_PASSWORD_FIELD) !== null,
    );
    await user.type(field(dialog, NEW_PASSWORD_FIELD), 'long fresh lock password');
    await user.type(field(dialog, NEW_REPEAT_FIELD), 'long fresh lock password');
    await user.click(button(dialog, 'Continue'));
    await until(
      'keep recovery step',
      () => within(dialog).queryByLabelText(KEEP_RECOVERY_FIELD) !== null,
    );
    await user.click(button(dialog, MAKE_NEW_KEY));
    await until(
      'new key shown',
      () => within(dialog).queryByText(NEW_KEY_VALID_WHEN_DONE) !== null,
    );
    expect(within(dialog).getByText(newKeyIdLine(NEW_SLOT))).toBeDefined();
    expect(within(dialog).getByRole('figure', { name: RECOVERY_TITLE })).toBeDefined();
    await user.click(button(dialog, COPY_LABEL));
    await until('copied toast', () => screen.queryByText(COPIED) !== null);
    await user.click(button(dialog, 'I saved it'));
    expect(m.keySaved).toHaveBeenCalledTimes(1);
    await user.type(field(dialog, CONFIRM_FIELD), TYPED_BACK);
    await user.click(button(dialog, 'Continue'));
    await until('confirm step', () => within(dialog).queryByText(NOT_YET_CHANGED) !== null);
    await user.click(button(dialog, 'Replace keys'));
    await until('done step', () => within(dialog).queryByText(DONE) !== null);
    expect(within(dialog).getByText(KEEP_PREVIOUS_RECOVERY_KEY)).toBeDefined();
    expect(m.onDone).toHaveBeenCalledTimes(1);
    await user.click(button(dialog, BACK_TO_SECURITY));
    expect(m.onClose).toHaveBeenCalledTimes(1);
  });

  test('a typed slot is never dropped by an empty answer, and Drop it confirms before sending DROP_WORD', async () => {
    const sent: string[] = [];
    const { user, dialog } = mount({
      open: async () => KEEP_ACCOUNT_Q,
      answer: async (_id, value) => {
        sent.push(value);
        return sent.length === 1 ? again({ kind: 'empty' }) : taken(null);
      },
    });
    await user.click(button(dialog, 'Continue'));
    await user.type(field(dialog, OPENER), 'recovery');
    await user.click(button(dialog, OPEN_LABEL));
    await until(
      'keep account step',
      () => within(dialog).queryByText(ONLY_RECOVERY_AFTER_DROP) !== null,
    );
    await user.click(button(dialog, KEEP_IT));
    await until('empty alert', () => within(dialog).queryByText(KEEP_EMPTY) !== null);
    await user.click(button(dialog, DROP_IT));
    await until('drop confirm', () => within(dialog).queryByText(dropConfirm(ACCOUNT)) !== null);
    await user.click(button(dialog, DROP_CONFIRM));
    await until('confirm step', () => within(dialog).queryByText(NOT_YET_CHANGED) !== null);
    expect(sent).toEqual(['', DROP_WORD]);
  });

  test('closing or locking after a new recovery key was shown discards the plan and announces it is not valid', async () => {
    const m = mount({ open: async () => NEW_KEY_Q });
    await m.user.click(button(m.dialog, 'Continue'));
    await m.user.type(field(m.dialog, OPENER), 'open');
    await m.user.click(button(m.dialog, OPEN_LABEL));
    await until(
      'new key shown',
      () => within(m.dialog).queryByText(NEW_KEY_VALID_WHEN_DONE) !== null,
    );
    await m.user.click(button(m.dialog, 'Close'));
    await until('op_discard called', () => h.of('op_discard').length === 1);
    expect(screen.queryByText(NEW_KEY_NOT_VALID)).not.toBeNull();
    expect(m.onClose).toHaveBeenCalledTimes(1);

    cleanup();
    const m2 = mount({ open: async () => NEW_KEY_Q });
    await m2.user.click(button(m2.dialog, 'Continue'));
    await m2.user.type(field(m2.dialog, OPENER), 'open');
    await m2.user.click(button(m2.dialog, OPEN_LABEL));
    await until(
      'new key shown 2',
      () => within(m2.dialog).queryByText(NEW_KEY_VALID_WHEN_DONE) !== null,
    );
    await act(async () => {
      sessionLocked();
    });
    expect(endedAwaySnapshot().some((item) => item.text === NEW_KEY_NOT_VALID && item.failed)).toBe(
      true,
    );
  });

  test('Cancel is offered until the new vault is written; cancelling stops with a toast', async () => {
    expect(keyChangeCancellableAt(null, false)).toBe(true);
    expect(
      keyChangeCancellableAt({ index: 1, total: 6, title: 'Marking the key change' }, false),
    ).toBe(true);
    expect(
      keyChangeCancellableAt({ index: 2, total: 6, title: 'Writing the new vault' }, false),
    ).toBe(false);
    expect(keyChangeCancellableAt({ index: 1, total: 2, title: 'Finishing' }, true)).toBe(false);

    const opId = h.newOperation([stage(1, 6, 'Marking the key change'), cancelled()]);
    const held = h.holdRuns();
    const m = mount({ plan: planOf(opId), open: async () => null });
    await m.user.click(button(m.dialog, 'Continue'));
    await m.user.type(field(m.dialog, OPENER), 'open');
    await m.user.click(button(m.dialog, OPEN_LABEL));
    await until('confirm step', () => within(m.dialog).queryByText(NOT_YET_CHANGED) !== null);
    await m.user.click(button(m.dialog, 'Replace keys'));
    await until('run started', () => h.of('op_execute').length === 1);
    await m.user.click(button(m.dialog, 'Cancel'));
    await until('op_cancel sent', () => h.of('op_cancel').length === 1);
    await act(async () => {
      held.end();
      await settleIpc();
    });
    await until('cancel toast', () => screen.queryByText(KEY_CHANGE_CANCELLED) !== null);
    expect(m.onClose).toHaveBeenCalledTimes(1);
  });

  test('a finish skips questions, hints previous secrets on a wrong secret, and never says Done', async () => {
    let calls = 0;
    const opId = h.newOperation([
      stage(1, 2, 'Handing over'),
      stage(2, 2, 'Finishing'),
      completed(FINISHED),
    ]);
    const m = mount({
      opened: 'finish',
      plan: planOf(opId, { finishing: true, interrupted: true, rows: [], newLockPassword: false }),
      open: async () => {
        calls += 1;
        if (calls === 1) {
          return Promise.reject(
            uiError(DESKTOP_ERROR_CODES.AUTH_FAILED, 'authentication failed', { exhausted: false }),
          );
        }
        return null;
      },
    });
    expect(within(m.dialog).getByText(FINISH_INTERRUPTED)).toBeDefined();
    await m.user.click(button(m.dialog, 'Continue'));
    await m.user.type(field(m.dialog, OPENER), 'wrong');
    await m.user.click(button(m.dialog, OPEN_LABEL));
    await until(
      'previous secrets hint',
      () => within(m.dialog).queryByText(PREVIOUS_SECRETS_MAY_OPEN) !== null,
    );
    await m.user.type(field(m.dialog, OPENER), 'right');
    await m.user.click(button(m.dialog, OPEN_LABEL));
    await until('finish confirm', () => within(m.dialog).queryByText(FINISH_NOT_YET) !== null);
    await m.user.click(button(m.dialog, 'Finish'));
    await until('finish done', () => within(m.dialog).queryByText(FINISH_WHAT.finished) !== null);
    expect(within(m.dialog).queryByText(DONE)).toBeNull();
  });

  test('confirm_hello cannot be answered here and keeps Next disabled', async () => {
    const { user, dialog } = mount({ open: async () => HELLO_Q });
    await user.click(button(dialog, 'Continue'));
    await user.type(field(dialog, OPENER), 'open');
    await user.click(button(dialog, OPEN_LABEL));
    await until('hello refusal', () => within(dialog).queryByText(CONFIRM_HELLO_HERE) !== null);
    expect((button(dialog, 'Continue') as HTMLButtonElement).disabled).toBe(true);
  });

  test('copy key failure surfaces via ErrorPanel and wrong recovery key shows RECOVERY_WRONG', async () => {
    const copyErr = uiError(DESKTOP_ERROR_CODES.INTERNAL, 'clipboard unavailable');
    const { user, dialog } = mount({
      open: async () => KEEP_RECOVERY_Q,
      answer: async () => again({ kind: 'wrong' }),
      copyKey: async () => Promise.reject(copyErr),
    });
    await user.click(button(dialog, 'Continue'));
    await user.type(field(dialog, OPENER), 'open');
    await user.click(button(dialog, OPEN_LABEL));
    await until(
      'keep recovery step',
      () => within(dialog).queryByLabelText(KEEP_RECOVERY_FIELD) !== null,
    );
    await user.type(field(dialog, KEEP_RECOVERY_FIELD), 'wrong key');
    await user.click(button(dialog, KEEP_IT));
    await until('recovery wrong', () => within(dialog).queryByText(RECOVERY_WRONG) !== null);

    cleanup();
    const m2 = mount({
      open: async () => NEW_KEY_Q,
      copyKey: async () => Promise.reject(copyErr),
    });
    await m2.user.click(button(m2.dialog, 'Continue'));
    await m2.user.type(field(m2.dialog, OPENER), 'open');
    await m2.user.click(button(m2.dialog, OPEN_LABEL));
    await until(
      'new key',
      () => within(m2.dialog).queryByRole('button', { name: COPY_LABEL }) !== null,
    );
    await m2.user.click(button(m2.dialog, COPY_LABEL));
    await until(
      'copy error shown',
      () => within(m2.dialog).queryByText('clipboard unavailable') !== null,
    );
    expect(COPY_GONE).toBeTruthy();
    expect(failed(uiError(DESKTOP_ERROR_CODES.INTERNAL, 'noop'))).toBeTruthy();
  });
});
