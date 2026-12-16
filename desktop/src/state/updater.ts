// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Hook backing Settings -> About -> Updates (`update_check` and `update_install`).
import { useCallback, useState } from 'react';
import { uiErrorOf, updateCheck, updateInstall } from '../ipc/api';
import type { UiError } from '../ipc/generated/UiError';
import type { UpdateCheck } from '../ipc/generated/UpdateCheck';
import type { UpdateInstallResult } from '../ipc/generated/UpdateInstallResult';

export type UpdaterStatus =
  | { kind: 'idle' }
  | { kind: 'checking' }
  | { kind: 'checked'; check: UpdateCheck }
  | { kind: 'installing'; check: UpdateCheck }
  | { kind: 'installed'; check: UpdateCheck; result: UpdateInstallResult }
  | { kind: 'error'; error: UiError; lastCheck: UpdateCheck | null };

export function useUpdater() {
  const [status, setStatus] = useState<UpdaterStatus>({ kind: 'idle' });

  const check = useCallback(async () => {
    setStatus({ kind: 'checking' });
    try {
      const result = await updateCheck();
      setStatus({ kind: 'checked', check: result });
    } catch (reason) {
      setStatus({ kind: 'error', error: uiErrorOf(reason), lastCheck: null });
    }
  }, []);

  const install = useCallback(async (currentCheck: UpdateCheck) => {
    const expectedVersion = currentCheck.latestVersion;
    if (!expectedVersion || !currentCheck.canAutoInstall) return;
    setStatus({ kind: 'installing', check: currentCheck });
    try {
      const result = await updateInstall({ expectedVersion, relaunch: true });
      setStatus({ kind: 'installed', check: currentCheck, result });
    } catch (reason) {
      setStatus({ kind: 'error', error: uiErrorOf(reason), lastCheck: currentCheck });
    }
  }, []);

  return { status, check, install };
}
