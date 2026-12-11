// SPDX-License-Identifier: FSL-1.1-Apache-2.0
import { afterEach, describe, expect, test } from 'bun:test';
import { clearMocks } from '@tauri-apps/api/mocks';
import { settleIpc } from '../../test/settle';
import * as api from '../api';
import { resetOperations } from '../operations';
import { installMockIpc } from './index';
import { MOCK_RECOVERY_KEY, MOCK_STORE_PASSWORD } from './lock';

afterEach(async () => {
  await settleIpc();
  resetOperations();
  clearMocks();
});

describe('mock keyChange', () => {
  test('rekey walks through new password, empty keep_recovery_key -> new key, copy/save/confirm, and completes', async () => {
    installMockIpc({ opDelayMs: 0, secrets: 'locked' });
    await api.unlockWithPassword(MOCK_STORE_PASSWORD);

    const plan = await api.opPlanRekey();
    expect(plan.finishing).toBe(false);
    expect(plan.newLockPassword).toBe(true);

    const q1 = await api.opKeyChangeOpen(plan.plan.opId, MOCK_STORE_PASSWORD);
    expect(q1).toEqual({ kind: 'new_lock_password' });

    const q2 = await api.opKeyChangeAnswer(plan.plan.opId, 'brand new lock password');
    expect(q2.kind).toBe('taken');
    expect(q2.kind === 'taken' && q2.next?.kind).toBe('keep_recovery_key');

    const q3 = await api.opKeyChangeAnswer(plan.plan.opId, '');
    expect(q3.kind).toBe('taken');
    expect(q3.kind === 'taken' && q3.next?.kind).toBe('new_recovery_key');

    await api.copyRecoveryKey(plan.plan.opId);
    await api.opRecoveryKeySaved(plan.plan.opId);
    await expect(api.copyRecoveryKey(plan.plan.opId)).rejects.toThrow();

    const q4 = await api.opKeyChangeAnswer(plan.plan.opId, MOCK_RECOVERY_KEY.replace('\n', ' '));
    expect(q4).toEqual({ kind: 'taken', advice: null, next: null });
  });

  test('rotating mode plans finish, while rotation=running refuses with key_change_running', async () => {
    installMockIpc({ opDelayMs: 0, secrets: 'rotating', rotation: 'running' });
    await api.unlockWithPassword(MOCK_STORE_PASSWORD);
    await expect(api.opPlanRekey()).rejects.toMatchObject({
      error: { code: 'apprafter::secrets::key_change_running' },
    });

    await settleIpc();
    resetOperations();
    clearMocks();
    installMockIpc({ opDelayMs: 0, secrets: 'rotating' });
    await api.unlockWithPassword(MOCK_STORE_PASSWORD);
    const fin = await api.opPlanRekey();
    expect(fin.finishing).toBe(true);
    expect(fin.interrupted).toBe(true);
    const next = await api.opKeyChangeOpen(fin.plan.opId, MOCK_STORE_PASSWORD);
    expect(next).toBeNull();
  });
});
