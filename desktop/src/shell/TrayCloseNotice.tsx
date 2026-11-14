// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The first-close notice (WI-907): what closing the window honestly means, shown once while the
// window is still visible, before close-to-tray is trusted. Pure and unwired — WI-898 owns the
// runtime: it hears the native shell's pending `TrayCloseNotice` (a native-minted `request_id`
// this component never sees, mints or parses), places the notice outside the LockGate and inside
// the QuitGate, and hands the choice back through `tray_notice_reply`. Nothing here talks to the
// tray, IPC, effects or persisted state, and no capability is probed or guessed: the caller's
// current Settings, the store's secrets mode and the app's lock state are the whole truth, and
// the only ways out are the two explicit callbacks. The copy stays honest in every state:
// closing hides the window and never locks the app or changes a held key; an already-locked app
// stays locked; a standing auto-lock names its idle period without promising any of it remains;
// Never, or App lock off, promises no timer at all; checking follows the store's secrets mode,
// and a protection change in flight promises nothing. Continuing only says the user wants
// close-to-tray — the window hides on a close only if a tray is really available — and neither
// choice touches a setting. The whole notice (copy and controls) sits inside one narrow
// `data-tray-close-notice` marker, so a later LockGate change (WI-898, not this file) can leave
// the owner's answer out of the idle timer: the native close must not reset it.
import { useId } from 'react';
import { Button } from '../components/Button';
import { ErrorPanel } from '../components/ErrorPanel';
import { InfoIcon } from '../components/icons';
import { ModalFrame } from '../components/Modal';
import type { AutoLock } from '../ipc/generated/AutoLock';
import type { SecretsMode } from '../ipc/generated/SecretsMode';
import type { Settings } from '../ipc/generated/Settings';
import type { UiError } from '../ipc/generated/UiError';

export interface TrayCloseNoticeProps {
  /** The settings as they are right now; read once for wording, never written. */
  readonly settings: Settings;
  /** The target store's secrets mode: which standing checking sentence the notice says. */
  readonly mode: SecretsMode;
  /** Whether the app is locked at the moment the notice is shown. */
  readonly locked: boolean;
  /** While a caller's reply is in flight both buttons refuse and Esc does nothing. */
  readonly busy?: boolean;
  /**
   * While a Continue reply itself waits, only Continue refuses: Cancel stays callable (WI-898),
   * for a close the user would rather take back than wait on. Narrower than `busy`, which
   * keeps its old both-buttons meaning for existing callers.
   */
  readonly pendingContinue?: boolean;
  /** A failed reply, shown as the alert it is; the notice stays open either way. */
  readonly error?: UiError | null;
  /** The user chose close-to-tray. Not called while busy. */
  readonly onContinue: () => void;
  /** The user dismissed only this notice; the window stays where it is. Not called while busy. */
  readonly onCancel: () => void;
}

const TITLE = 'Keep AppRafter running in the tray';
const KEEP_RUNNING = 'Keep running';
const CANCEL = 'Cancel';

const HIDE_QUIT =
  'Closing this window hides AppRafter to the tray; the app keeps running. Open the window again from the tray icon. Quit in the tray menu exits the app completely.';

const CHOICE_COPY =
  'Keep running only says you want close-to-tray: the window hides on close only if a tray is really available on this desktop. Neither choice changes any setting.';

/**
 * What closing means for locking, honestly per the state and the saved auto-lock: a locked app
 * stays locked, an unlocked one stays unlocked with its key held, and the timer (when there is
 * one) is named as an idle period — never as minutes left.
 */
function lockCopy(locked: boolean, lockEnabled: boolean, autoLock: AutoLock): string {
  if (locked) {
    return 'AppRafter is locked right now and stays locked in the tray: closing the window neither locks nor unlocks the app.';
  }
  const stays =
    'AppRafter is unlocked and stays unlocked: closing the window neither locks the app nor changes the key it holds.';
  if (!lockEnabled) return `${stays} App lock is off, so nothing locks the app on a timer.`;
  if (autoLock === 'never') {
    return `${stays} Auto-lock is set to Never, so nothing locks the app on a timer.`;
  }
  return `${stays} Auto-lock stays on: after ${autoLock} min without use the app locks itself, hidden or not.`;
}

/** The standing checking sentence, per the store's secrets mode; a change in flight promises nothing. */
function checkCopy(mode: SecretsMode): string {
  if (mode === 'files') return 'Checking continues while the app is locked.';
  if (mode === 'locked') {
    return 'Checking pauses while the app is locked and resumes when it unlocks.';
  }
  return 'This store is changing its protection; whether checking continues while the app is locked depends on the store.';
}

/**
 * The first-close notice: the one-time explanation for close-to-tray (WI-907). Pure, unwired.
 * `busy` freezes the whole notice as before; `pendingContinue` freezes only the Continue
 * control, leaving Cancel — its button and Esc — reachable while the reply waits.
 */
export function TrayCloseNotice(p: TrayCloseNoticeProps) {
  const id = useId();
  const busy = p.busy === true;
  const continuing = p.pendingContinue === true;
  const guard = (alsoRefuse: boolean, action: () => void) => () => {
    if (busy || alsoRefuse) return;
    action();
  };
  return (
    <ModalFrame
      labelledBy={`${id}-title`}
      describedBy={`${id}-body`}
      width={460}
      layer="confirm"
      variant="alert"
      onClose={guard(false, p.onCancel)}
      closable={!busy}
      dismissOnBackdrop
    >
      <div className="alert-form" data-tray-close-notice="">
        <div className="alert-head">
          <InfoIcon className="alert-icon" aria-hidden="true" />
          <div className="alert-titles">
            <h2 className="alert-title" id={`${id}-title`}>
              {TITLE}
            </h2>
            <div className="alert-body" id={`${id}-body`}>
              <p>{HIDE_QUIT}</p>
              <p>{lockCopy(p.locked, p.settings.lockEnabled, p.settings.autoLock)}</p>
              <p>{checkCopy(p.mode)}</p>
              <p>{CHOICE_COPY}</p>
            </div>
          </div>
        </div>
        {p.error != null && <ErrorPanel error={p.error} />}
        <div className="alert-foot">
          {/* Cancel stays callable while only a Continue waits (WI-898): a user who would
              rather not wait can take the close back without the first answer's leave. */}
          <Button size={32} onClick={guard(false, p.onCancel)} disabled={busy}>
            {CANCEL}
          </Button>
          {/* While the reply runs it waits, focusable: a browser drops the focus of a control it
              disables onto the page, out of reach of the dialog's Esc and Tab (review #1). */}
          <Button
            size={32}
            variant="primary"
            onClick={guard(continuing, p.onContinue)}
            pending={busy || continuing}
          >
            {KEEP_RUNNING}
          </Button>
        </div>
      </div>
    </ModalFrame>
  );
}
