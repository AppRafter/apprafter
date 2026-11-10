// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Settings › Tray (WI-901): the tray icon's badge and close-to-tray, as a pure section kept
// unwired until the native capability and close behavior exist (WI-898). Presentation only:
// the capability is an explicit prop — never probed here — and not-yet-probed stays 'unknown',
// never 'unsupported'; an 'unavailable' or 'unsupported' row says only the caller's words, as
// given. The saved settings are echoed as they are: losing the capability dims the rows and
// keeps the saved booleans, and no capability change ever saves. Closing is not locking: the
// close row names what checking does while the app is locked, per the store's secrets mode,
// and the standing auto-lock honestly — Never keeps no timer. Every change is one patch
// callback for the container to save; nothing here talks to the tray, closes, hides or locks
// anything.
import { Eyebrow } from '../../components/Eyebrow';
import { SettingRow } from '../../components/SettingRow';
import { Switch } from '../../components/Switch';
import type { AutoLock } from '../../ipc/generated/AutoLock';
import type { SecretsMode } from '../../ipc/generated/SecretsMode';
import type { Settings } from '../../ipc/generated/Settings';
import { notifierLockPolicyCopy } from '../../state/notifierCopy';

/**
 * The caller-supplied tray capability. A temporary view-facing shape: replaced by the agreed
 * generated IPC type when the native seam lands (WI-898). A probe that has not answered or is
 * not in place yet is 'unknown', never 'unsupported'; the reason strings are the caller's safe
 * words, shown as given.
 */
export type TrayCapability =
  | { status: 'available' }
  | { status: 'unknown'; reason?: string }
  | { status: 'unavailable'; reason: string }
  | { status: 'unsupported'; reason: string };

export interface TraySettingsProps {
  readonly settings: Settings;
  /** The target store's secrets mode: which standing lock sentence the close row shows. */
  readonly mode: SecretsMode;
  /** The reported tray capability, for wording only; this section queries no source. */
  readonly capability: TrayCapability;
  readonly onSave: (change: Partial<Settings>) => void;
  /** While a save is in flight the actual controls are frozen, not only dimmed. */
  readonly busy?: boolean;
}

const COUNT_LABEL = 'Count in the tray icon';
const CLOSE_LABEL = 'Close to tray';
const COUNT_SUB = 'pending approvals across the targets AppRafter checks';
const UNKNOWN_SUB = 'Whether this desktop can show a tray icon has not been checked.';
const NOT_LOCKING = 'Closing does not lock the app';

/** The close row's standing lock sentence, per the store's secrets mode. */
function modeCopy(mode: SecretsMode): string {
  if (mode === 'files') return 'Checking continues while the app is locked.';
  if (mode === 'locked') {
    return 'Checking pauses while the app is locked and resumes when it unlocks.';
  }
  return `${notifierLockPolicyCopy(mode)}.`;
}

/** What closing means for locking, honestly per the saved auto-lock: Never keeps no timer. */
function autoLockCopy(autoLock: AutoLock): string {
  if (autoLock === 'never') {
    return `${NOT_LOCKING}; auto-lock is set to Never, so the app is not locked on a timer.`;
  }
  return `${NOT_LOCKING}; auto-lock locks it after ${autoLock} min without use.`;
}

/** Why the rows are dimmed: the caller's words, shown as given; null when they are offered. */
function capabilityWhy(capability: TrayCapability): string | null {
  switch (capability.status) {
    case 'available':
      return null;
    case 'unknown':
      return capability.reason ?? UNKNOWN_SUB;
    case 'unavailable':
    case 'unsupported':
      return capability.reason;
  }
}

/** Tray: the tray icon's badge and close-to-tray (WI-901). Presentational, unwired. */
export function TraySettings(p: TraySettingsProps) {
  const off = p.capability.status !== 'available' || p.busy === true;
  const why = capabilityWhy(p.capability);
  return (
    <>
      <Eyebrow>Tray</Eyebrow>
      <SettingRow
        label={COUNT_LABEL}
        sub={why ?? COUNT_SUB}
        disabled={off}
        control={
          <Switch
            label={COUNT_LABEL}
            checked={p.settings.trayBadge}
            disabled={off}
            onChange={(trayBadge) => p.onSave({ trayBadge })}
          />
        }
      />
      <SettingRow
        label={CLOSE_LABEL}
        sub={why ?? `${modeCopy(p.mode)} ${autoLockCopy(p.settings.autoLock)}`}
        disabled={off}
        control={
          <Switch
            label={CLOSE_LABEL}
            checked={p.settings.closeToTray}
            disabled={off}
            onChange={(closeToTray) => p.onSave({ closeToTray })}
          />
        }
      />
    </>
  );
}
