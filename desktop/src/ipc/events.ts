// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// What Rust pushes to the page: `lock-changed` on every lock transition, `store-changed` when a
// re-read finds the target store changed (a terminal's `lock on` or `lock off`, a store root
// others can now change: D.4a F17), and `quitting` when a quit begins with operations to wait for.
// `inbox-changed` and `pulse-changed` are the notifier's payloadless hints (WI-812/813): each says
// only "read again", never carrying the data — `inbox_list` and `notifier_info` are its RPCs.
// `tray-changed` is the tray's payloadless hint (WI-951): it says only "read `tray_info` again".
// `navigate` carries the shell's next view as plain data (WI-986); its producer is native (WI-983).
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import {
  INBOX_CHANGED,
  LOCK_CHANGED,
  NAVIGATE,
  PULSE_CHANGED,
  QUITTING,
  STORE_CHANGED,
  TRAY_CHANGED,
  WINDOW_VISIBILITY,
} from './generated/events';
import type { LockState } from './generated/LockState';
import type { Navigate } from './generated/Navigate';
import type { Quitting } from './generated/Quitting';
import type { WindowVisibility } from './generated/WindowVisibility';

/** Calls `handler` with the new state on every lock transition; resolves with the unlisten. */
export function onLockChanged(handler: (state: LockState) => void): Promise<UnlistenFn> {
  return listen<LockState>(LOCK_CHANGED, (event) => handler(event.payload));
}

/**
 * Calls `handler` when Rust's re-read finds the target store changed, locked or not; resolves with
 * the unlisten. No payload: what changed is app_info's to say.
 */
export function onStoreChanged(handler: () => void): Promise<UnlistenFn> {
  return listen(STORE_CHANGED, () => handler());
}

/** Calls `handler` when a quit begins with operations running; resolves with the unlisten. */
export function onQuitting(handler: (quitting: Quitting) => void): Promise<UnlistenFn> {
  return listen<Quitting>(QUITTING, (event) => handler(event.payload));
}

/**
 * Calls `handler` when the notifier appended to or changed the inbox; resolves with the unlisten.
 * No payload: what changed is `inbox_list`'s to say.
 */
export function onInboxChanged(handler: () => void): Promise<UnlistenFn> {
  return listen(INBOX_CHANGED, () => handler());
}

/**
 * Calls `handler` when the notifier re-read its targets' pulses; resolves with the unlisten.
 * No payload: what changed is `notifier_info`'s to say.
 */
export function onPulseChanged(handler: () => void): Promise<UnlistenFn> {
  return listen(PULSE_CHANGED, () => handler());
}

/**
 * Calls `handler` when the tray's cached state changed (WI-951); resolves with the unlisten.
 * No payload: what changed is `tray_info`'s to say. Answered while locked, as the read is.
 */
export function onTrayChanged(handler: () => void): Promise<UnlistenFn> {
  return listen(TRAY_CHANGED, () => handler());
}

/**
 * Calls `handler` with the navigation the shell should perform (§4.12): a target name and a
 * section, never a resolved pointer — where the tab is, what it shows, is the shell's own
 * session state to answer (WI-986, through the Inbox's own open). The name is frozen (WI-784's
 * contracts); the native publisher is WI-983's. Resolves with the unlisten.
 */
export function onNavigate(handler: (navigate: Navigate) => void): Promise<UnlistenFn> {
  return listen<Navigate>(NAVIGATE, (event) => handler(event.payload));
}

/**
 * Calls `handler` with the window's visibility facts on every native snapshot or change
 * (§4.12, B81; WI-814); resolves with the unlisten. The payload is the whole snapshot: the
 * show replays it, so a late subscriber still answers what the window is now.
 */
export function onWindowVisibility(
  handler: (visibility: WindowVisibility) => void,
): Promise<UnlistenFn> {
  return listen<WindowVisibility>(WINDOW_VISIBILITY, (event) => handler(event.payload));
}
