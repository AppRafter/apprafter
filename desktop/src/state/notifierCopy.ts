// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Plain words for the notifier's presentation (WI-693): unwired copy policy only. Each mapper
// turns an already-reported typed tag into a UI string. Nothing here derives a notifier state,
// reads a clock or a store, or echoes a free-form error payload. The store lock policy is
// described conditionally ("while the app is locked") because a protected store can be in use
// while the UI is unlocked; a secrets mode is never stated as the app's current lock state.
import type { GapReason } from '../ipc/generated/GapReason';
import type { NotifierState } from '../ipc/generated/NotifierState';
import type { SecretsMode } from '../ipc/generated/SecretsMode';

/**
 * A store's standing notification-check policy for a secrets mode — a general description, not
 * the notifier's current state.
 */
export function notifierLockPolicyCopy(mode: SecretsMode): string {
  switch (mode) {
    case 'files':
      return 'Notification checks continue while the app is locked';
    case 'locked':
      return 'Notification checks pause while the app is locked and run once after it unlocks';
    case 'locking':
    case 'unlocking':
    case 'rotating':
      return "Notification checks follow this store's usual lock policy once the protection change completes";
  }
}

/**
 * Words for a Rust-reported notifier status tag (§4.6): carried and formatted, never re-derived
 * from the secrets mode, the app lock, or staleness.
 */
export function notifierStateCopy(status: NotifierState['status']): string {
  switch (status) {
    case 'running':
      return 'Checking targets for new notifications';
    case 'paused':
      return 'Notifications are paused';
    case 'store_refused':
      return 'Notifications are paused: the target store could not be used';
    case 'settings_unreadable':
      return "Notification settings could not be read — check each target's Notifications";
    case 'second_instance':
      return 'Another AppRafter is checking these targets';
    case 'no_targets':
      return 'No targets are being watched for notifications';
  }
}

/**
 * Words for a reported historical gap reason (B92): echoed as reported, past tense, never
 * filtered or reclassified by the current secrets mode.
 */
export function notifierGapReasonCopy(reason: GapReason): string {
  switch (reason) {
    case 'locked':
      return 'AppRafter was locked';
    case 'not_running':
      return 'AppRafter was not running';
    case 'store_refused':
      return 'The target store could not be used';
    case 'target_off':
      return 'Notifications were off for this target';
  }
}

/**
 * What the notifier keeps at rest, said in one sentence on the Security page (WI-826; overview
 * Q3, B51, B94): the metadata and message-heads it holds, that it holds no credential, and that
 * the owner-only file is not encrypted — programs running as the owner read it even while the
 * target store is locked. Static words about the file's standing contents: never the notifier's
 * current state, and no target, application or approval is named here.
 */
export const NOTIFICATION_PRIVACY =
  'Notifications keep target, application and approval names and the start of failure messages in a file in AppRafter’s data folder; it holds no credential. This owner-only file is not encrypted; programs running as you can read it even while the target store is locked.';
