// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The words the notification-permission surfaces show (WI-995): one module, so the mounted tests
// hold both surfaces to the same sentences. Everything here is honest about what the OS allowed:
// quiet, unknown and unsupported claim no grant, and a denial names where macOS lets the owner
// change it. Nothing here asks, reads or invokes: asking is the port's (state/noticePermission),
// bound to WI-993's typed client at PlatformGate, macOS only. Windows has its own live words
// (WI-998) for the read-only port's answer — a denial there promises no override — while the
// static words remain the unbound fallback; what Windows then displays is unverified by
// AppRafter and said so in the README, never in the status.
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
 * bound a port — the Mac client (WI-995) or Windows's read-only one (WI-998) — refreshed by
 * every open of the dialog, so an authorization changed outside shows next time — and, with no
 * port, exactly the words the dialog showed before WI-995.
 */
export function settingsPermissionNote(os: Os, status: NoticePermissionStatus | null): string {
  if (status === null) return staticPermissionNote(os) ?? NOTICE_PERMISSION_UNCHECKED;
  if (status.asking) return ASKING;
  if (status.failed) return READ_FAILED;
  if (status.state === null) return NOTICE_PERMISSION_UNCHECKED;
  return os === 'windows'
    ? windowsPermissionNote(status.state)
    : noticePermissionNote(status.state);
}

/**
 * Windows's own live words (WI-998), for the state the read-only command answered: they speak of
 * the authorization Windows records, and the granted sentence simply says that Windows allows
 * the notifications. The denial promises no override: a policy can set it, and the read cannot
 * tell which control set it. `not_determined` and `quiet` are states the Windows read never
 * produces (it has no ask and no quiet hours); should one ever arrive, the words below claim
 * nothing. What Windows then shows on screen — banners and their clicks — is unverified by
 * AppRafter and said so in the README, never in this status.
 */
export function windowsPermissionNote(state: NoticePermissionState): string {
  switch (state) {
    case 'authorized':
      return 'Windows allows AppRafter’s notifications.';
    case 'denied':
      return 'Windows is set not to allow AppRafter’s notifications.';
    case 'unknown':
    case 'not_determined':
    case 'quiet':
      return 'Whether Windows allows AppRafter’s notifications could not be determined.';
    case 'unsupported':
      return 'AppRafter cannot deliver its own notifications here.';
  }
}

/** The pre-WI-995 words: Windows's banner note; the other platforms show the neutral one. */
export function staticPermissionNote(os: Os): string | null {
  if (os === 'windows') {
    return 'Windows controls banner display. Delivery from an installed copy of AppRafter has not yet been verified.';
  }
  return null;
}
