// SPDX-License-Identifier: FSL-1.1-Apache-2.0
import { afterEach, beforeEach, describe, expect, mock, test } from 'bun:test';
import { clearMocks } from '@tauri-apps/api/mocks';
import { cleanup, screen, waitFor } from '@testing-library/react';
import { ToastProvider } from '../../components/Toast';
import type { LockSlotKind } from '../../ipc/generated/LockSlotKind';
import type { SlotAddPlan } from '../../ipc/generated/SlotAddPlan';
import type { SlotView } from '../../ipc/generated/SlotView';
import { resetHeldPlans } from '../../ipc/heldPlans';
import { resetOperations } from '../../ipc/operations';
import { ADD_SLOT_TITLE, SLOT_NOTE_LINES } from '../../state/lockText';
import { completed, type Harness, installHarness } from '../../test/ipc';
import { renderScreen } from '../../test/screens';
import { settleIpc } from '../../test/settle';
import { AddSlotDialog } from './AddSlotDialog';

let h: Harness;
beforeEach(() => {
  h = installHarness();
});
afterEach(async () => {
  cleanup();
  await settleIpc();
  resetOperations();
  resetHeldPlans();
  clearMocks();
});

const REC: SlotView = {
  id: '3a4b5c6d00112233445566778899aabb',
  kind: 'recovery_key',
  label: 'recovery key',
  refused: null,
  notes: [],
};

const PW: SlotView = {
  id: '1a2b3c4d00112233445566778899aabb',
  kind: 'password',
  label: 'lock password',
  refused: null,
  notes: [],
};

const OS_PW: SlotView = {
  id: '2a3b4c5d00112233445566778899aabb',
  kind: 'os_password',
  label: 'alex on workstation',
  refused: null,
  notes: [],
};

function slotAddPlan(kind: LockSlotKind, replaces: SlotView[] = []): SlotAddPlan {
  const opId = h.newOperation([
    completed({
      store: '~/.config/apprafter',
      storeId: '3f9c0a1b7d2e4c56',
      added: { id: '2a3b4c5d00112233445566778899aabb', kind, label: 'alex on workstation' },
      replaced: [],
      openedWith: { id: REC.id ?? '', kind: 'recovery_key', label: 'recovery key' },
    }),
  ]);
  return {
    plan: {
      opId,
      class: 'bounded',
      title: 'Add a way to open secrets of ~/.config/apprafter',
      changes: [{ kind: 'Slot', object: kind, action: 'create', detail: 'new slot' }],
      target: null,
      expiresAtMs: Date.now() + 600_000,
      gesture: 'store_secret',
    },
    kind,
    replaces: replaces.map((r) => ({ id: r.id ?? '', kind: r.kind, label: r.label })),
    notes:
      kind === 'os_password'
        ? [
            { kind: 'account_password_offline' },
            { kind: 'manages_store' },
            { kind: 'machine_id_may_change' },
          ]
        : [],
  };
}

describe('AddSlotDialog (D.4b-g2)', () => {
  test('auto-plans the sole addable kind, shows B77 replace + B61/B70/B76 notes before secret, asks B2, confirms with typed kinds', async () => {
    const planFn = mock((kind: LockSlotKind) => Promise.resolve(slotAddPlan(kind, [OS_PW])));
    const supplyFn = mock(() =>
      Promise.resolve({ kind: 'short' as const, chars: 6, recommended: 15 }),
    );
    const onDone = mock();
    const onClose = mock();
    const user = renderScreen(
      <ToastProvider>
        <AddSlotDialog
          os="linux"
          slots={[PW, OS_PW, REC]}
          onlyRecoveryHere={false}
          auth={null}
          plan={planFn}
          supplyMaterial={supplyFn}
          onDone={onDone}
          onClose={onClose}
        />
      </ToastProvider>,
    );

    await screen.findByRole('dialog', { name: ADD_SLOT_TITLE });
    await waitFor(() => expect(planFn).toHaveBeenCalledWith('os_password'));

    // B77 replacement warning & B61/B70/B76 cost notes appear BEFORE any password is typed.
    expect(
      screen.getByText(/Replaces this computer's existing account-password slot/),
    ).toBeDefined();
    expect(screen.getByText(SLOT_NOTE_LINES.account_password_offline)).toBeDefined();
    expect(screen.getByText(SLOT_NOTE_LINES.manages_store)).toBeDefined();
    expect(screen.getByText(SLOT_NOTE_LINES.machine_id_may_change)).toBeDefined();

    await user.type(screen.getByLabelText('Account password'), 'short1');
    await user.click(screen.getByRole('button', { name: 'Continue' }));
    expect(await screen.findByText(/This account password is 6 characters/)).toBeDefined();
    await user.click(screen.getByRole('button', { name: 'Add it anyway' }));

    // Fresh-secret confirm names every typed kind active on the store.
    const confirmField = await screen.findByLabelText(
      'Lock password, account password, or recovery key',
    );
    await user.type(confirmField, 'store-secret');
    await user.click(screen.getByRole('button', { name: 'Add' }));
    await waitFor(() => expect(onDone).toHaveBeenCalledTimes(1));
  });

  test('offers choice when both password and os_password can be added', async () => {
    const planFn = mock((kind: LockSlotKind) => Promise.resolve(slotAddPlan(kind)));
    const supplyFn = mock(() => Promise.resolve(null));
    const user = renderScreen(
      <ToastProvider>
        <AddSlotDialog
          os="linux"
          slots={[REC]}
          onlyRecoveryHere
          auth={null}
          plan={planFn}
          supplyMaterial={supplyFn}
          onDone={mock()}
          onClose={mock()}
        />
      </ToastProvider>,
    );

    await screen.findByRole('dialog', { name: ADD_SLOT_TITLE });
    expect(screen.getByText('Account password')).toBeDefined();
    expect(screen.getByText('Separate lock password')).toBeDefined();
    await user.click(screen.getByText('Separate lock password'));
    await user.click(screen.getByRole('button', { name: 'Continue' }));
    await waitFor(() => expect(planFn).toHaveBeenCalledWith('password'));

    await user.type(screen.getByLabelText('Lock password'), 'a long separate password');
    await user.type(screen.getByLabelText('Repeat the lock password'), 'a long separate password');
    await user.click(screen.getByRole('button', { name: 'Continue' }));

    // When `onlyRecoveryHere` is true, confirm names `Recovery key` only.
    expect(await screen.findByLabelText('Recovery key')).toBeDefined();
  });
});
