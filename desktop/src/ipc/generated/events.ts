// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Generated from desktop/ipc/src/lock.rs, app_info.rs, quit.rs, notifier.rs and tray.rs by `just desktop-ipc-types`. Do not edit.

/** Emitted on every lock transition, with the new `LockState`. */
export const LOCK_CHANGED = 'lock-changed' as const;

/** Emitted when a re-read finds the target store changed; no payload: read `app_info` again. */
export const STORE_CHANGED = 'store-changed' as const;

/** Emitted when a quit begins with operations running, with `Quitting`. */
export const QUITTING = 'quitting' as const;

/** The notifier re-read its targets' pulses; no payload: read `notifier_info` when its handler lands. Dormant: the name is frozen; nothing emits it yet. */
export const PULSE_CHANGED = 'pulse-changed' as const;

/** The notifier appended to or changed the inbox; no payload: read `inbox_list` when its handler lands. Dormant: the name is frozen; nothing emits it yet. */
export const INBOX_CHANGED = 'inbox-changed' as const;

/** The window's visibility changed, with `WindowVisibility`. Dormant: the name is frozen; nothing emits it yet. */
export const WINDOW_VISIBILITY = 'window-visibility' as const;

/** The shell should navigate, with `Navigate`. Dormant: the name is frozen; nothing emits it yet. */
export const NAVIGATE = 'navigate' as const;

/** The tray's cached state changed; no payload: read `tray_info` when its handler lands. Dormant: the name is frozen; no publisher exists yet. */
export const TRAY_CHANGED = 'tray-changed' as const;
