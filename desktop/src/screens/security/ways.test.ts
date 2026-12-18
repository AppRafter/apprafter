// SPDX-License-Identifier: FSL-1.1-Apache-2.0
import { describe, expect, test } from 'bun:test';
import { addableKinds, everydayKindOf, initialProtectWay, planMatchesChoice } from './ways';

describe('security slot ways rules (D.4b-g2)', () => {
  test('addableKinds offers os_password on Linux/macOS and omits duplicate password', () => {
    expect(addableKinds('linux', [])).toEqual(['os_password', 'password']);
    expect(addableKinds('macos', [{ kind: 'password' }])).toEqual(['os_password']);
    expect(addableKinds('linux', [{ kind: 'os_password' }, { kind: 'recovery_key' }])).toEqual([
      'os_password',
      'password',
    ]);
    expect(addableKinds('windows', [])).toEqual(['password']);
    expect(addableKinds('windows', [{ kind: 'password' }])).toEqual([]);
  });

  test('everydayKindOf finds the non-recovery slot kind for Finish', () => {
    expect(everydayKindOf([{ kind: 'os_password' }, { kind: 'recovery_key' }])).toBe('os_password');
    expect(everydayKindOf([{ kind: 'password' }, { kind: 'recovery_key' }])).toBe('password');
    expect(everydayKindOf([{ kind: 'recovery_key' }])).toBe('password');
  });

  test('initialProtectWay preselects everyday when clear, never lock_password during backoff (B74)', () => {
    expect(initialProtectWay(undefined)).toBe('lock_password');
    expect(
      initialProtectWay({
        way: 'account_password',
        fallback: null,
        refused: null,
        notes: [],
        emptyEntryFallsBack: false,
      }),
    ).toBe('everyday');
    expect(
      initialProtectWay({
        way: 'account_password',
        fallback: null,
        refused: {
          code: 'apprafter::secrets::account_password_refused',
          message: 'wait',
          help: null,
          causes: [],
          fields: { reason: 'backoff', waitSecs: 45 },
        },
        notes: [],
        emptyEntryFallsBack: false,
      }),
    ).toBeNull();
    expect(
      initialProtectWay({
        way: 'lock_password',
        fallback: 'sandbox',
        refused: null,
        notes: [],
        emptyEntryFallsBack: false,
      }),
    ).toBe('lock_password');
  });

  test('planMatchesChoice rejects mismatched plans (M3)', () => {
    expect(planMatchesChoice('everyday', 'account_password')).toBe(true);
    expect(planMatchesChoice('everyday', 'lock_password')).toBe(false);
    expect(planMatchesChoice('lock_password', 'lock_password')).toBe(true);
    expect(planMatchesChoice('lock_password', 'account_password')).toBe(false);
  });
});
