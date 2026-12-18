// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The key change's rows on the Security page: the panel of a key change that has not finished,
// the Keys row of a locked store, and where StoreProtection shows each.
import { describe, expect, mock, test } from 'bun:test';
import { cleanup, render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import type { HolderHardening } from '../../ipc/generated/HolderHardening';
import type { LockSectionInfo } from '../../ipc/generated/LockSectionInfo';
import type { SecretsMode } from '../../ipc/generated/SecretsMode';
import type { UiError } from '../../ipc/generated/UiError';
import {
  FINISH_KEY_CHANGE,
  KEY_CHANGE_LOOKS_AGAIN,
  KEY_CHANGE_RUNNING,
  KEY_CHANGE_STOPPED,
  KEY_CHANGE_STOPPED_NOTE,
  KEYS_SUB,
  NEW_RECOVERY_KEY,
  REPLACE_KEYS,
  RETURN_TO_FILES,
} from '../../state/keyChangeText';
import { protectSub } from '../../state/lockText';
import { KeyChangeActions, KeyChangePanel } from './KeyChangePanel';
import { StoreProtection } from './StoreProtection';

const HARDENED: HolderHardening = {
  nonDumpable: true,
  denyAttach: null,
  coreOff: true,
  memoryLocked: true,
  processDacl: null,
};

const NOT_PRIVATE: UiError = {
  code: 'apprafter::secrets::store_not_private',
  message: 'other accounts can change the target store at ~/.config/apprafter',
  help: null,
  causes: [],
  fields: {},
};

function section(mode: SecretsMode): LockSectionInfo {
  return {
    report: {
      store: '~/.config/apprafter',
      storeId: '3f9c0a1b7d2e4c56',
      targets: ['prod'],
      mode,
      slots: [
        { id: null, kind: 'password', label: 'lock password', refused: null, notes: [] },
        { id: null, kind: 'recovery_key', label: 'recovery key', refused: null, notes: [] },
      ],
      windowMinutes: 5,
      window: { status: 'app' },
      limits: [{ kind: 'same_user_programs' }],
    },
    limits: [{ kind: 'same_user_programs' }],
    app: HARDENED,
  };
}

const button = (name: string) => screen.queryByRole('button', { name });

describe('the panel of a key change that has not finished', () => {
  test('stopped: said so, with Finish and Return to files', async () => {
    const onFinish = mock();
    const onReturnToFiles = mock();
    render(
      <KeyChangePanel running={false} onFinish={onFinish} onReturnToFiles={onReturnToFiles} />,
    );
    expect(screen.getByText(KEY_CHANGE_STOPPED)).toBeDefined();
    expect(screen.getByText(KEY_CHANGE_STOPPED_NOTE)).toBeDefined();
    const user = userEvent.setup();
    await user.click(button(FINISH_KEY_CHANGE) as HTMLElement);
    await user.click(button(RETURN_TO_FILES) as HTMLElement);
    expect(onFinish).toHaveBeenCalledTimes(1);
    expect(onReturnToFiles).toHaveBeenCalledTimes(1);
  });

  test('running in another AppRafter process: said so, with no Finish and no Return to files', () => {
    render(<KeyChangePanel running onFinish={mock()} onReturnToFiles={mock()} />);
    expect(screen.getByText(KEY_CHANGE_RUNNING)).toBeDefined();
    expect(screen.getByText(KEY_CHANGE_LOOKS_AGAIN)).toBeDefined();
    expect(screen.queryByText(KEY_CHANGE_STOPPED)).toBeNull();
    expect(screen.queryAllByRole('button')).toHaveLength(0);
  });

  test('without a Finish to run, none is offered; Return to files still is', () => {
    render(<KeyChangePanel running={false} onReturnToFiles={mock()} />);
    expect(button(FINISH_KEY_CHANGE)).toBeNull();
    expect(button(RETURN_TO_FILES)).not.toBeNull();
  });
});

describe('the Keys row', () => {
  test('Replace keys and New recovery key, each its own; while an operation runs both wait, saying which', async () => {
    const onAction = mock();
    const { rerender } = render(<KeyChangeActions busyWith={null} onAction={onAction} />);
    expect(screen.getByText(KEYS_SUB)).toBeDefined();
    const user = userEvent.setup();
    await user.click(button(REPLACE_KEYS) as HTMLElement);
    await user.click(button(NEW_RECOVERY_KEY) as HTMLElement);
    expect(onAction.mock.calls).toEqual([['rekey'], ['recovery']]);
    rerender(<KeyChangeActions busyWith="Renew the token of prod" onAction={onAction} />);
    expect(screen.getByText('Wait for Renew the token of prod to end.')).toBeDefined();
    expect((button(REPLACE_KEYS) as HTMLButtonElement).disabled).toBe(true);
    expect((button(NEW_RECOVERY_KEY) as HTMLButtonElement).disabled).toBe(true);
  });
});

describe('StoreProtection: where the key change rows show', () => {
  interface More {
    readonly problem?: UiError;
    readonly withKeyChange?: boolean;
    readonly running?: boolean;
    readonly busyWith?: string;
  }

  function show(mode: SecretsMode, more: More = {}) {
    const onAction = mock();
    const onKeyChange = mock();
    render(
      <StoreProtection
        os="linux"
        mode={mode}
        protectedStore={mode !== 'files'}
        info={section(mode)}
        problem={more.problem ?? null}
        error={null}
        onAction={onAction}
        rotationRunning={more.running ?? false}
        busyWith={more.busyWith ?? null}
        {...(more.withKeyChange !== false && { onKeyChange })}
      />,
    );
    return { user: userEvent.setup(), onAction, onKeyChange };
  }

  test('StoreProtection: a key change that has not finished shows its panel — Finish runs the key change flow, Return to files is Stop protecting — and no Keys row', async () => {
    const { user, onAction, onKeyChange } = show('rotating');
    expect(screen.getByText(protectSub('rotating'))).toBeDefined();
    expect(screen.getByText(KEY_CHANGE_STOPPED)).toBeDefined();
    expect(button(REPLACE_KEYS)).toBeNull();
    await user.click(button(FINISH_KEY_CHANGE) as HTMLElement);
    expect(onKeyChange.mock.calls).toEqual([['finish']]);
    await user.click(button(RETURN_TO_FILES) as HTMLElement);
    expect(onAction.mock.calls).toEqual([['stop']]);
    expect(onKeyChange).toHaveBeenCalledTimes(1);
  });

  test('StoreProtection: running in another process, the panel says so and offers nothing', () => {
    show('rotating', { running: true });
    expect(screen.getByText(KEY_CHANGE_RUNNING)).toBeDefined();
    expect(button(FINISH_KEY_CHANGE)).toBeNull();
    expect(button(RETURN_TO_FILES)).toBeNull();
  });

  test('StoreProtection: a locked store has the Keys row, its buttons run the key change flow and wait for an operation', async () => {
    const { user, onKeyChange } = show('locked');
    expect(screen.queryByText(KEY_CHANGE_STOPPED)).toBeNull();
    await user.click(button(REPLACE_KEYS) as HTMLElement);
    expect(onKeyChange.mock.calls).toEqual([['rekey']]);
    cleanup();
    show('locked', { busyWith: 'Remove target lab' });
    expect((button(REPLACE_KEYS) as HTMLButtonElement).disabled).toBe(true);
  });

  test('StoreProtection: files, an interrupted Protect or Stop, a store problem, or no flow to run show no key change row at all', () => {
    for (const mode of ['files', 'locking', 'unlocking'] as const) {
      show(mode);
      expect(button(REPLACE_KEYS), mode).toBeNull();
      expect(screen.queryByText(KEY_CHANGE_STOPPED), mode).toBeNull();
      cleanup();
    }
    show('locked', { problem: NOT_PRIVATE });
    expect(button(REPLACE_KEYS)).toBeNull();
    cleanup();
    show('locked', { withKeyChange: false });
    expect(button(REPLACE_KEYS)).toBeNull();
  });
});
