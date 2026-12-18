// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The permission copy (WI-995) held to exact, honest sentences: quiet, unknown and unsupported
// claim no grant; the denial names where macOS lets the owner change it; the unbound fallback is
// exactly the words the dialog showed before WI-995 — Windows's alone, the other platforms
// neutral.
import { describe, expect, test } from 'bun:test';
import type { NoticePermissionStatus } from './noticePermission';
import {
  NOTICE_PERMISSION_UNCHECKED,
  noticePermissionAskExplanation,
  noticePermissionCouldNotAsk,
  noticePermissionNote,
  settingsPermissionNote,
  staticPermissionNote,
  windowsPermissionNote,
} from './noticePermissionCopy';

const GRANT = 'macOS allows AppRafter to show notifications.';
const DENIED =
  'macOS is set not to allow notifications from AppRafter. To change this, allow AppRafter in System Settings › Notifications.';
const WINDOWS_STATIC =
  'Windows controls banner display. Delivery from an installed copy of AppRafter has not yet been verified.';
const WINDOWS_GRANTED = 'Windows allows AppRafter’s notifications.';
const WINDOWS_DENIED = 'Windows is set not to allow AppRafter’s notifications.';
const WINDOWS_UNKNOWN = 'Whether Windows allows AppRafter’s notifications could not be determined.';

const status = (over: Partial<NoticePermissionStatus> = {}): NoticePermissionStatus => ({
  state: null,
  failed: false,
  asking: false,
  ...over,
});

describe('noticePermissionCopy', () => {
  test('authorized is the only sentence that claims the grant', () => {
    expect(noticePermissionNote('authorized')).toBe(GRANT);
    for (const state of ['denied', 'not_determined', 'quiet', 'unknown', 'unsupported'] as const) {
      expect(noticePermissionNote(state)).not.toBe(GRANT);
      expect(noticePermissionNote(state)).not.toContain('allows AppRafter to show');
    }
  });

  test('denied tells the owner where macOS keeps the permission', () => {
    expect(noticePermissionNote('denied')).toBe(DENIED);
    expect(noticePermissionNote('denied')).toContain('System Settings › Notifications');
  });

  test('quiet and unknown say the delivery is not confirmed, never that it is', () => {
    expect(noticePermissionNote('quiet')).toBe(
      'macOS has not confirmed that AppRafter’s notifications can be delivered now.',
    );
    expect(noticePermissionNote('unknown')).toBe(
      'Whether macOS allows AppRafter’s notifications could not be determined.',
    );
  });

  test('unsupported says the app cannot deliver here, claiming nothing either way', () => {
    expect(noticePermissionNote('unsupported')).toBe(
      'AppRafter cannot deliver its own notifications here.',
    );
  });

  test('the static words are Windows’s alone; the other platforms are neutral', () => {
    expect(staticPermissionNote('windows')).toBe(WINDOWS_STATIC);
    expect(staticPermissionNote('macos')).toBeNull();
    expect(staticPermissionNote('linux')).toBeNull();
  });

  test('the ask explains why, before any system prompt, and its failure is honest', () => {
    expect(noticePermissionAskExplanation()).toBe(
      'Get a notification when a change needs your approval. Choose Continue to ask macOS for permission.',
    );
    expect(noticePermissionCouldNotAsk()).toBe('AppRafter could not ask macOS just now.');
  });

  test('with no status (no port), the note is exactly what the dialog showed before WI-995', () => {
    expect(settingsPermissionNote('windows', null)).toBe(WINDOWS_STATIC);
    expect(settingsPermissionNote('macos', null)).toBe(NOTICE_PERMISSION_UNCHECKED);
    expect(settingsPermissionNote('linux', null)).toBe(NOTICE_PERMISSION_UNCHECKED);
  });

  test('a bound dialog maps its status honestly', () => {
    expect(settingsPermissionNote('macos', status({ state: 'authorized' }))).toBe(GRANT);
    expect(settingsPermissionNote('macos', status({ state: null }))).toBe(
      NOTICE_PERMISSION_UNCHECKED,
    );
    expect(settingsPermissionNote('macos', status({ failed: true }))).toBe(
      'Notification permission could not be checked.',
    );
    expect(settingsPermissionNote('macos', status({ asking: true }))).toBe(
      'Asking macOS to allow AppRafter’s notifications…',
    );
    expect(settingsPermissionNote('macos', status({ state: 'unsupported' }))).toBe(
      noticePermissionNote('unsupported'),
    );
  });

  test('Windows’s granted sentence is the only claim', () => {
    expect(windowsPermissionNote('authorized')).toBe(WINDOWS_GRANTED);
    for (const state of ['denied', 'not_determined', 'quiet', 'unknown', 'unsupported'] as const) {
      // The exact sentences are pinned by the totals test below; here the only property is
      // that no other state shares the granted sentence.
      expect(windowsPermissionNote(state)).not.toBe(WINDOWS_GRANTED);
    }
  });

  test('Windows’s denial names no override the read cannot promise', () => {
    expect(windowsPermissionNote('denied')).toBe(WINDOWS_DENIED);
    expect(windowsPermissionNote('denied')).not.toContain('change');
    expect(windowsPermissionNote('denied')).not.toContain('Settings ›');
  });

  test('Windows’s undetermined and unproduced states claim nothing, and unsupported says the app cannot deliver here', () => {
    for (const state of ['unknown', 'not_determined', 'quiet'] as const) {
      expect(windowsPermissionNote(state)).toBe(WINDOWS_UNKNOWN);
    }
    expect(windowsPermissionNote('unsupported')).toBe(
      'AppRafter cannot deliver its own notifications here.',
    );
  });

  test('Windows’s bound dialog maps its status honestly; the unbound fallback stays static', () => {
    expect(settingsPermissionNote('windows', status({ state: 'authorized' }))).toBe(
      WINDOWS_GRANTED,
    );
    expect(settingsPermissionNote('windows', status({ state: 'denied' }))).toBe(WINDOWS_DENIED);
    expect(settingsPermissionNote('windows', status({ state: 'unknown' }))).toBe(WINDOWS_UNKNOWN);
    expect(settingsPermissionNote('windows', status({ failed: true }))).toBe(
      'Notification permission could not be checked.',
    );
    expect(settingsPermissionNote('windows', status({ state: null }))).toBe(
      NOTICE_PERMISSION_UNCHECKED,
    );
    expect(settingsPermissionNote('windows', null)).toBe(WINDOWS_STATIC);
  });
});
