// SPDX-License-Identifier: FSL-1.1-Apache-2.0
import { afterEach, describe, expect, mock, test } from 'bun:test';
import { QueryClientProvider } from '@tanstack/react-query';
import { clearMocks } from '@tauri-apps/api/mocks';
import { cleanup, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { ToastProvider } from '../../components/Toast';
import * as api from '../../ipc/api';
import type { SlotView } from '../../ipc/generated/SlotView';
import { installMockIpc } from '../../ipc/mock';
import { MOCK_STORE_PASSWORD } from '../../ipc/mock/lock';
import {
  ONLY_RECOVERY_HERE,
  REMOVE_SLOT_KEEPS,
  SLOT_NOTE_LINES,
  SLOT_REFUSALS,
  STORE_SECRET_FIELD,
} from '../../state/lockText';
import { PlatformContext } from '../../state/platform';
import { createQueryClient } from '../../state/queryClient';
import { appInfo } from '../../test/fixtures';
import { settleIpc } from '../../test/settle';
import { RemoveSlotFlow } from './LockFlow';
import { OpenedBy } from './OpenedBy';

afterEach(async () => {
  cleanup();
  await settleIpc();
  clearMocks();
});

const PW_ID = '1a2b3c4d00112233445566778899aabb';
const OS_ID = '2a3b4c5d00112233445566778899aabb';
const REC_ID = '3a4b5c6d00112233445566778899aabb';

describe('OpenedBy (D.4b-g1a)', () => {
  test('renders slot titles, short ids, notes, refusals, mirror rows, and onlyRecoveryHere banner', async () => {
    const onRemove = mock();
    const slots: SlotView[] = [
      {
        id: OS_ID,
        kind: 'os_password',
        label: 'alex on workstation',
        refused: 'gesture_not_here',
        notes: [
          { kind: 'account_password_offline' },
          { kind: 'os_password_other_computer' },
          { kind: 'manages_store' },
        ],
      },
      {
        id: PW_ID,
        kind: 'password',
        label: 'lock password',
        refused: null,
        notes: [],
      },
      {
        id: REC_ID,
        kind: 'recovery_key',
        label: 'recovery key',
        refused: null,
        notes: [],
      },
      {
        id: null,
        kind: 'password',
        label: 'mirror row',
        refused: null,
        notes: [{ kind: 'not_checked_here' }],
      },
    ];
    const user = userEvent.setup();
    render(<OpenedBy slots={slots} mode="locked" onlyRecoveryHere onRemove={onRemove} />);

    expect(screen.getByText(ONLY_RECOVERY_HERE)).toBeDefined();
    expect(screen.getByText('2a3b4c5d')).toBeDefined();
    expect(screen.getByText('1a2b3c4d')).toBeDefined();
    expect(screen.getByText('3a4b5c6d')).toBeDefined();
    expect(screen.getByText(/alex on workstation/)).toBeDefined();
    expect(screen.getByText(SLOT_REFUSALS.gesture_not_here)).toBeDefined();
    expect(screen.getByText(SLOT_NOTE_LINES.account_password_offline)).toBeDefined();
    expect(screen.getByText(SLOT_NOTE_LINES.os_password_other_computer)).toBeDefined();
    expect(screen.getByText(SLOT_NOTE_LINES.manages_store)).toBeDefined();
    expect(screen.getByText(SLOT_NOTE_LINES.not_checked_here)).toBeDefined();

    // Only locked rows with a real id other than recovery_key get Remove… (so 2 buttons: os_password + password).
    const buttons = screen.getAllByRole('button', { name: 'Remove…' });
    expect(buttons).toHaveLength(2);
    const secondButton = buttons[1];
    expect(secondButton).toBeDefined();
    if (secondButton !== undefined) {
      await user.click(secondButton);
    }
    expect(onRemove).toHaveBeenCalledWith(slots[1]);
  });

  test('Add a way to open it… and Add again… open Add flow on locked stores', async () => {
    const onAdd = mock();
    const user = userEvent.setup();
    const slots: SlotView[] = [
      {
        id: OS_ID,
        kind: 'os_password',
        label: 'alex on workstation',
        refused: null,
        notes: [{ kind: 'account_password_changed' }],
      },
      { id: REC_ID, kind: 'recovery_key', label: 'recovery key', refused: null, notes: [] },
    ];
    render(<OpenedBy slots={slots} mode="locked" os="linux" onAdd={onAdd} />);
    await user.click(screen.getByRole('button', { name: 'Add a way to open it…' }));
    expect(onAdd).toHaveBeenCalledWith();
    await user.click(screen.getByRole('button', { name: 'Add again…' }));
    expect(onAdd).toHaveBeenCalledWith('os_password');
  });

  test('mirror rows and non-locked modes render no Remove… button', () => {
    const slots: SlotView[] = [
      { id: null, kind: 'password', label: 'lock password', refused: null, notes: [] },
      { id: REC_ID, kind: 'recovery_key', label: 'recovery key', refused: null, notes: [] },
    ];
    const { rerender } = render(<OpenedBy slots={slots} mode="rotating" onRemove={mock()} />);
    expect(screen.queryByRole('button', { name: 'Remove…' })).toBeNull();
    rerender(<OpenedBy slots={slots} mode="locking" onRemove={mock()} />);
    expect(screen.queryByRole('button', { name: 'Remove…' })).toBeNull();
  });

  test('RemoveSlotFlow confirms with fresh store secret on mock IPC and removes the slot', async () => {
    installMockIpc({ secrets: 'locked', opDelayMs: 0 });
    await api.unlockWithPassword(MOCK_STORE_PASSWORD);
    const onDone = mock();
    const onClose = mock();
    const slot: SlotView = {
      id: PW_ID,
      kind: 'password',
      label: 'lock password',
      refused: null,
      notes: [],
    };
    const user = userEvent.setup();
    render(
      <QueryClientProvider client={createQueryClient()}>
        <PlatformContext
          value={appInfo({
            secrets: {
              mode: 'locked',
              slots: ['password', 'recovery_key'],
              protected: true,
              store: '~/.config/apprafter',
              problem: null,
              helloHere: false,
              onlyRecoveryHere: false,
              rotationRunning: false,
            },
          })}
        >
          <ToastProvider>
            <RemoveSlotFlow slot={slot} onDone={onDone} onClose={onClose} />
          </ToastProvider>
        </PlatformContext>
      </QueryClientProvider>,
    );

    const dialog = await screen.findByRole('dialog', { name: 'Remove Lock password (1a2b3c4d)' });
    expect(dialog.textContent).toContain(REMOVE_SLOT_KEEPS);
    await user.type(screen.getByLabelText(STORE_SECRET_FIELD), MOCK_STORE_PASSWORD);
    await user.click(screen.getByRole('button', { name: 'Remove' }));
    await waitFor(() => expect(onDone).toHaveBeenCalledTimes(1));
  });
});
