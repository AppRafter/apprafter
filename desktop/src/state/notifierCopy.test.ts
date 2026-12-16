// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// WI-693: pure presentation-copy tests. Inputs are only the frozen generated tag literals; no
// transport fixtures, no business records, and no claim that a notifier currently runs.
import { expect, test } from 'bun:test';
import type { GapReason } from '../ipc/generated/GapReason';
import type { NotifierState } from '../ipc/generated/NotifierState';
import type { SecretsMode } from '../ipc/generated/SecretsMode';
import { notifierGapReasonCopy, notifierLockPolicyCopy, notifierStateCopy } from './notifierCopy';

const MODES: readonly SecretsMode[] = ['files', 'locking', 'locked', 'unlocking', 'rotating'];
const STATUSES: readonly NotifierState['status'][] = [
  'running',
  'paused',
  'store_refused',
  'settings_unreadable',
  'second_instance',
  'no_targets',
];
const REASONS: readonly GapReason[] = ['locked', 'not_running', 'store_refused', 'target_off'];

test('every secrets mode has a store policy description, and files is not described as a pause', () => {
  for (const mode of MODES) {
    expect(notifierLockPolicyCopy(mode)).toBeTypeOf('string');
  }
  expect(notifierLockPolicyCopy('files')).toContain('continue while the app is locked');
  expect(notifierLockPolicyCopy('files')).not.toContain('pause');
});

test('the protected-store policy is conditional "while the app is locked", never a current-lock claim', () => {
  const locked = notifierLockPolicyCopy('locked');
  expect(locked).toContain('pause while the app is locked');
  expect(locked).toContain('after it unlocks');
  // "locked" names a store mode, not the app's current lock state: the phrase stays conditional.
  expect(locked.startsWith('The app is locked')).toBe(false);
  expect(locked).not.toContain('is currently locked');
  expect(locked).not.toContain('continue');
});

test('transitional modes stay neutral: no running, unlocked, or fully available claims', () => {
  for (const mode of ['locking', 'unlocking', 'rotating'] as const) {
    const copy = notifierLockPolicyCopy(mode);
    expect(copy).not.toContain('continue while');
    expect(copy).not.toContain('is unlocked');
    expect(copy).not.toContain('fully available');
    expect(copy).not.toContain('is running');
  }
});

test('every Rust-reported status tag has generic words, with no cause invented and no payload echoed', () => {
  for (const status of STATUSES) {
    expect(notifierStateCopy(status)).toBeTypeOf('string');
  }
  expect(notifierStateCopy('running')).toBe('Checking targets for new notifications');
  expect(notifierStateCopy('paused')).toBe('Notifications are paused');
  // store_refused stays generic: the carried UiError is never echoed or summarised here.
  expect(notifierStateCopy('store_refused')).toBe(
    'Notifications are paused: the target store could not be used',
  );
  expect(notifierStateCopy('settings_unreadable')).toBe(
    "Notification settings could not be read — check each target's Notifications",
  );
  expect(notifierStateCopy('second_instance')).toBe('Another AppRafter is checking these targets');
  expect(notifierStateCopy('no_targets')).toBe('No targets are being watched for notifications');
});

test('state words are not re-derived from the store mode or the app lock', () => {
  expect(notifierStateCopy('running')).not.toContain('locked');
  expect(notifierStateCopy('paused')).not.toContain('locked');
  expect(notifierStateCopy('paused')).not.toContain('store');
});

test('every historical gap reason is echoed as reported, past tense, never reclassified', () => {
  for (const reason of REASONS) {
    expect(notifierGapReasonCopy(reason)).toBeTypeOf('string');
  }
  expect(notifierGapReasonCopy('locked')).toBe('AppRafter was locked');
  expect(notifierGapReasonCopy('not_running')).toBe('AppRafter was not running');
  expect(notifierGapReasonCopy('store_refused')).toBe('The target store could not be used');
  expect(notifierGapReasonCopy('target_off')).toBe('Notifications were off for this target');
  // A historical locked gap is never rewritten by the current store mode (this mapper takes none).
  expect(notifierGapReasonCopy('locked')).toContain('was locked');
  expect(notifierGapReasonCopy('locked')).not.toContain('is locked');
});

test('policy words, state words, and history words keep their distinct purposes', () => {
  // The files policy is a standing description, not the notifier's state, and vice versa.
  expect(notifierLockPolicyCopy('files')).not.toBe(notifierStateCopy('running'));
  expect(notifierLockPolicyCopy('locked')).not.toBe(notifierStateCopy('paused'));
  expect(notifierGapReasonCopy('locked')).not.toBe(notifierLockPolicyCopy('locked'));
});
