// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// How the UI names the OS mechanism that confirms the device owner (AppInfo.auth.method):
// "Confirm with Windows Hello next.", "Ask for your account password before…"; what it says
// when a check is refused, on the lock screen and in the confirm dialog alike; and the countdown
// of Rust's back-off after too many failures, from how long Rust says it still refuses.
import { useCallback, useEffect, useState } from 'react';
import type { AuthMethod } from '../ipc/generated/AuthMethod';
import { CORE_ERROR_CODES } from '../ipc/generated/core-errors';
import { DESKTOP_ERROR_CODES } from '../ipc/generated/errors';
import type { LockSlotKind } from '../ipc/generated/LockSlotKind';
import type { UiError } from '../ipc/generated/UiError';
import type { UnavailableReason } from '../ipc/generated/UnavailableReason';
import { notTheSecretLine, recoveryKeyLine, typeSecretFieldLine } from './lockText';

const PROMPTS: Record<AuthMethod, string> = {
  windows_hello: 'Windows Hello',
  windows_credential: 'your Windows password',
  mac_local_authentication: 'Touch ID or your Mac password',
  polkit: 'your account password',
  pam: 'your account password',
  fake: 'the test build prompt',
};

export function authPrompt(method: AuthMethod): string {
  return PROMPTS[method];
}

/** What a refusal says while Rust's back-off holds, `seconds` (rounded up) before it ends. */
export function retryLine(seconds: number): string {
  return `Too many failed attempts. Try again in ${seconds} s.`;
}

/**
 * Too many attempts, and the OS's own limit holds — Windows Hello's, an account Windows locked
 * out, Touch ID's, PAM's — whose end Rust is not told.
 */
const TRY_LATER = 'Too many failed attempts. The system will let you try again later.';

const WRONG_PASSWORD = 'That password is not right.';

const BUSY = 'A check is already open. Finish it, then try again.';

/**
 * The `auth_unavailable` reasons that come with a way on, in plain words. Keyed by the generated
 * reasons, so a reason Rust renames or drops fails the type check.
 */
const UNAVAILABLE: Partial<Record<UnavailableReason, string>> = {
  // Linux: polkit has no agent to show its dialog; the app's own field takes over.
  no_agent: 'The system could not show its password prompt.',
  // The field was used where the OS prompts itself (a stale field, or a lock in between): the
  // re-read app_info then takes the field away, and the OS's prompt is the way.
  use_system_prompt: 'The system asks for your password itself now. Try again.',
  // Linux: polkit could not prompt and the process runs under no_new_privs (Flatpak, bubblewrap,
  // NoNewPrivileges=yes), so set-gid unix_chkpwd cannot verify the password safely.
  no_new_privs:
    'AppRafter cannot check your account password safely here because it runs under no_new_privs (such as Flatpak or bubblewrap).',
  // The mirror (Linux): polkit refused outside an active session, where the app's own field is
  // the way; the re-read app_info then brings the field.
  use_password_field: 'Use your system password here instead.',
  // Windows: the right password, expired or one that must change at the next sign-in. Nothing
  // is held, and Rust keeps a plan: the owner changes it in the system, then tries again here.
  password_expired: 'Your system password has expired. Change it, then try again.',
  // A PAM backend outcome: the verification could not be completed, and the result does not
  // establish that the password is incorrect — earlier stack modules may have run, and the
  // attempt still counts. Not "nothing was tried" either: this answer comes after a PAM call.
  // The diagnostics say where to look, and no account or store reset should be inferred from
  // this error.
  auth_backend_error:
    'The system could not complete the password verification. Check the application and system diagnostics.',
  // Linux: PAM ABI preflight detected an incompatible or unverifiable PAM auth stack before asking
  // for a password or contacting PAM/NSS.
  auth_backend_incompatible:
    'System password authentication is unavailable because the host PAM stack is incompatible with this build. Start a polkit authentication agent or launch AppRafter with matching system libraries.',
};

export function authUnavailableRemedy(reason: UnavailableReason | null | undefined): string | null {
  return reason ? (UNAVAILABLE[reason] ?? null) : null;
}

export function preservesConfiguredLock(reason: UnavailableReason | null | undefined): boolean {
  return reason === 'auth_backend_incompatible';
}

/**
 * `not_permitted_here`: the OS refuses here for good as things stand — an administrator's polkit
 * rule, a Windows account outside its logon hours or with a password that must change. Final,
 * so it never says to try again.
 */
const NOT_PERMITTED =
  "This computer's settings do not allow AppRafter to ask for your password here.";

/** UNAVAILABLE's line for `reason` as a refusal's fields carry it; only its own keys count. */
function unavailableLine(reason: unknown): string | undefined {
  return typeof reason === 'string' && Object.hasOwn(UNAVAILABLE, reason)
    ? UNAVAILABLE[reason as UnavailableReason]
    : undefined;
}

export interface AuthRefusal {
  /** What to say, a line each: what the OS said, or the app's own words. */
  readonly lines: readonly string[];
  /**
   * Rust's back-off refuses every attempt for this long (`fields.retryInMs`): the page holds
   * the field or the button and counts it down with retryLine. `null` when nothing is held.
   */
  readonly retryInMs: number | null;
}

/** What the OS said during a check of the app's own field (PAM's messages), never the password. */
function messagesOf(error: UiError): string[] {
  const messages = error.fields.messages;
  if (!Array.isArray(messages)) return [];
  return messages.filter(
    (message): message is string => typeof message === 'string' && message.trim() !== '',
  );
}

/** How long Rust's back-off still refuses (`fields.retryInMs`), when it says so. */
function retryInMsOf(error: UiError): number | null {
  const ms = error.fields.retryInMs;
  return typeof ms === 'number' && Number.isFinite(ms) && ms > 0 ? ms : null;
}

/**
 * What a refused unlock or confirmation says. `viaField`: the password came from the app's own
 * field, so a failure is about that password — the OS's own words when it gave any. Too many
 * failures, whichever way the owner was asked: when Rust's back-off holds, how long it does
 * (`retryInMs`, counted down by the page; the Windows credential dialog has the back-off too);
 * when the OS's own limit holds, that the system lets the owner try later — never only
 * "authentication failed", which would hide a locked account. Any other failure through the
 * OS's prompt is shown as Rust words it. `secret`: `store` when the field took the target store's
 * lock password or recovery key (D.4a), whose wrong answer is D19's.
 */
export function authRefusal(
  error: UiError,
  viaField: boolean,
  secret: 'system' | 'store' = 'system',
  kinds?: readonly LockSlotKind[],
): AuthRefusal {
  // D.4a (critic A finding 26): a mistyped recovery key in the store's field, in the words the
  // Protect dialog uses for it.
  if (secret === 'store' && error.code === CORE_ERROR_CODES.SECRETS_RECOVERY_KEY_INVALID) {
    return { lines: [recoveryKeyLine(error.fields) ?? error.message], retryInMs: null };
  }
  if (error.code === DESKTOP_ERROR_CODES.AUTH_FAILED) {
    const retryInMs = retryInMsOf(error);
    const exhausted = error.fields.exhausted === true;
    const said = viaField ? messagesOf(error) : [];
    // Turned away by the back-off itself, the password was not checked: nothing says it was
    // wrong, and the countdown says the rest.
    if (retryInMs !== null) return { lines: said, retryInMs };
    if (exhausted) return { lines: [...said, TRY_LATER], retryInMs: null };
    if (viaField) {
      const wrong = secret === 'store' ? notTheSecretLine(kinds) : WRONG_PASSWORD;
      return { lines: said.length > 0 ? said : [wrong], retryInMs: null };
    }
  }
  if (error.code === DESKTOP_ERROR_CODES.AUTH_BUSY) return { lines: [BUSY], retryInMs: null };
  if (error.code === DESKTOP_ERROR_CODES.AUTH_UNAVAILABLE) {
    const reason = error.fields.reason;
    // D.4a T75: on a protected store the system's prompt opens nothing; the field is the way.
    if (secret === 'store' && reason === ('use_password_field' satisfies UnavailableReason)) {
      return { lines: [typeSecretFieldLine(kinds)], retryInMs: null };
    }
    // What the OS said of it (the field's route) comes first: the more specific words.
    if (reason === ('not_permitted_here' satisfies UnavailableReason)) {
      return { lines: [...(viaField ? messagesOf(error) : []), NOT_PERMITTED], retryInMs: null };
    }
    const line = unavailableLine(reason);
    if (line !== undefined) return { lines: [line], retryInMs: null };
  }
  return { lines: [error.message], retryInMs: null };
}

/**
 * The countdown of Rust's back-off: `[secondsLeft, start]`. `start(ms)` holds from now for `ms`
 * (a refusal's `retryInMs`), by the monotonic `performance.now()`; `secondsLeft` is the whole
 * seconds left, rounded up — never 0 while it holds — or `null` when nothing is held. It ticks
 * when the shown number changes. Rust measured `ms` before its answer crossed IPC, so this ends
 * a little after Rust's refusal does, never before.
 */
export function useRetryCountdown(): readonly [number | null, (ms: number) => void] {
  const [held, setHeld] = useState<{ until: number; left: number } | null>(null);
  const until = held?.until ?? null;
  useEffect(() => {
    if (until === null) return;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const tick = () => {
      const left = until - performance.now();
      if (left <= 0) {
        setHeld(null);
        return;
      }
      setHeld({ until, left });
      // Wake when the rounded-up second changes.
      timer = setTimeout(tick, left % 1000 || 1000);
    };
    tick();
    return () => clearTimeout(timer);
  }, [until]);
  const start = useCallback((ms: number) => {
    setHeld(ms > 0 ? { until: performance.now() + ms, left: ms } : null);
  }, []);
  return [held === null ? null : Math.ceil(held.left / 1000), start];
}
