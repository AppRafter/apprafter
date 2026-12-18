// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Pure rules for Protect's "How it opens" step and Add a way to open it… (D.4b-g2).
import type { LockOnWay } from '../../ipc/generated/LockOnWay';
import type { LockOnWayArg } from '../../ipc/generated/LockOnWayArg';
import type { LockOnWays } from '../../ipc/generated/LockOnWays';
import type { LockSlotKind } from '../../ipc/generated/LockSlotKind';
import type { Os } from '../../ipc/generated/Os';
import type { SlotView } from '../../ipc/generated/SlotView';

export type AddableSlotKind = 'os_password' | 'password';

/**
 * Which ways to open secrets this OS and store can add (D.4b B18, B26, B54, B77):
 * - Linux/macOS always offer `os_password` (adds or replaces this computer's slot in place);
 * - Any OS offers `password` iff the store does not already hold a lock password.
 */
export function addableKinds(
  os: Os,
  slots: readonly Pick<SlotView, 'kind'>[],
): readonly AddableSlotKind[] {
  const out: AddableSlotKind[] = [];
  if (os === 'linux' || os === 'macos') {
    out.push('os_password');
  }
  if (!slots.some((slot) => slot.kind === 'password')) {
    out.push('password');
  }
  return out;
}

/** First non-recovery slot kind in `store.yaml` during an interrupted Protect (B56). */
export function everydayKindOf(slots: readonly Pick<SlotView, 'kind'>[]): LockSlotKind {
  return slots.find((slot) => slot.kind !== 'recovery_key')?.kind ?? 'password';
}

/** Initial selection for Protect's "How it opens" step (B55, B74). */
export function initialProtectWay(ways: LockOnWays | null | undefined): LockOnWayArg | null {
  if (ways === null || ways === undefined) return 'lock_password';
  if (ways.way === 'account_password') {
    // B74: back-off holds -> everyday is disabled and lock password MUST NOT be preselected.
    return ways.refused !== null ? null : 'everyday';
  }
  return 'lock_password';
}

/**
 * M3 (c4 critic): typed account password must never settle on a `LockPassword` plan, and a chosen
 * separate lock password must match `lock_password`.
 */
export function planMatchesChoice(choice: LockOnWayArg, planWay: LockOnWay): boolean {
  return choice === 'everyday' ? planWay !== 'lock_password' : planWay === 'lock_password';
}
