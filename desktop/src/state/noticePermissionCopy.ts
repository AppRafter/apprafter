// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The words the notification-permission surfaces show (WI-995): one module, so the mounted tests
// hold both surfaces to the same sentences. Everything here is honest about what the OS allowed:
// quiet, unknown and unsupported claim no grant, and a denial names where macOS lets the owner
// change it. Nothing here asks, reads or invokes: asking is the port's (state/noticePermission),
// bound to WI-993's typed client at PlatformGate, macOS only. The static words are Windows's
// alone — the platforms the app-owned Mac permission does not cover keep exactly what they
// showed before WI-995.
import type { Os } from '../ipc/generated/Os';
import type { NoticePermissionState, NoticePermissionStatus } from './noticePermission';

/** The section's neutral words: nothing has been checked, no state is claimed. */
export const NOTICE_PERMISSION_UNCHECKED = 'Notification permission has not been checked.';

const ASKING = 'Asking macOS to allow AppRafter’s notifications…';
const READ_FAILED = 'Notification permission could not be checked.';

/** The standing note for a permission state, as the honest record named it. */
export function noticePermissionNote(state: NoticePermissionState): string {
  switch (state) {
    case 'authorized':
      return 'macOS allows AppRafter to show notifications.';
    case 'denied':
      return 'macOS is set not to allow notifications from AppRafter. To change this, allow AppRafter in System Settings › Notifications.';
    case 'not_determined':
      return 'AppRafter has not asked macOS for notification permission yet.';
    case 'quiet':
      return 'macOS has not confirmed that AppRafter’s notifications can be delivered now.';
    case 'unknown':
      return 'Whether macOS allows AppRafter’s notifications could not be determined.';
    case 'unsupported':
      return 'AppRafter cannot deliver its own notifications here.';
  }
}

/** The inline panel after a request that never reached the OS, or was refused before it could. */
export function noticePermissionCouldNotAsk(): string {
  return 'AppRafter could not ask macOS just now.';
}

/** The first unlock's one short reason, before the Continue that asks macOS. */
export function noticePermissionAskExplanation(): string {
  return 'Get a notification when a change needs your approval. Choose Continue to ask macOS for permission.';
}

/**
 * The note under the notify switch (Settings › Notifications): the live status once the gate has
 * bound the Mac client — refreshed by every open of the dialog, so an authorization granted
 * outside (System Settings) shows next time — and, with no port, exactly the words the dialog
 * showed before WI-995.
 */
export function settingsPermissionNote(os: Os, status: NoticePermissionStatus | null): string {
  if (status === null) return staticPermissionNote(os) ?? NOTICE_PERMISSION_UNCHECKED;
  if (status.asking) return ASKING;
  if (status.failed) return READ_FAILED;
  if (status.state === null) return NOTICE_PERMISSION_UNCHECKED;
  return noticePermissionNote(status.state);
}

/** The pre-WI-995 words: Windows's banner note; the other platforms show the neutral one. */
export function staticPermissionNote(os: Os): string | null {
  if (os === 'windows') {
    return 'Windows controls banner display. Delivery from an installed copy of AppRafter has not yet been verified.';
  }
  return null;
}
