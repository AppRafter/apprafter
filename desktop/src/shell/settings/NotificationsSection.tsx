// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Settings › Notifications (D.5-h2, O-d1): OS notifications for a waiting MigrationPlan, the
// tray badge and close-to-tray. Pure presentation: the OS prop only names the OS (osName), the
// tray's availability and the permission note are the caller's words — never probed, requested
// or inferred here — the lock timing comes from the caller, and the secrets mode only picks
// which already-approved sentence (notifierCopy) a row shows. Nothing here calls the tray, asks
// for permission, or closes, hides or locks anything: every row asks through one onSave patch.
import type { ReactNode } from 'react';
import { Eyebrow } from '../../components/Eyebrow';
import { SettingRow } from '../../components/SettingRow';
import { Switch } from '../../components/Switch';
import type { Os } from '../../ipc/generated/Os';
import type { SecretsMode } from '../../ipc/generated/SecretsMode';
import type { Settings } from '../../ipc/generated/Settings';
import { notifierLockPolicyCopy } from '../../state/notifierCopy';
import { osName } from '../../state/platform';

/** Caller-supplied tray availability, for presentation only; this section queries no source. */
export type TrayAvailability = 'available' | 'unavailable' | 'unknown';

export interface NotificationsSectionProps {
  readonly settings: Settings;
  /** The OS, for the static name in the notify row's sub; never a platform probe. */
  readonly os: Os;
  /** The target store's secrets mode: which standing policy sentence a row shows. */
  readonly mode: SecretsMode;
  /** The reported tray availability, for wording only; unknown is never called unavailable. */
  readonly trayAvailability: TrayAvailability;
  /** The permission state in the caller's words, under the notify row; null: not checked yet. */
  readonly permissionNote: ReactNode | null;
  /**
   * The caller's effective auto-lock minutes for the close-to-tray wording — never read from the
   * saved settings or re-derived here. Null: the timing is unavailable, and the row says so.
   */
  readonly effectiveAutoLockMinutes: 5 | 10 | 30 | null;
  readonly onSave: (change: Partial<Settings>) => void;
  /** While a save is in flight the actual controls are frozen, not only dimmed. */
  readonly busy?: boolean;
}

const NOTIFY_LABEL = 'Notify about new approvals';
const COUNT_LABEL = 'Count in the tray icon';
const CLOSE_LABEL = 'Close to tray';
const PERMISSION_UNCHECKED = 'Notification permission has not been checked.';
const TRAY_UNAVAILABLE = 'This desktop shows no tray icons';
const TRAY_UNKNOWN = 'Tray availability has not been checked.';
const COUNT_SUB = 'pending approvals across the targets AppRafter checks';

/** The notify row's sub: what an OS notification means, and where the store pauses it. */
function notifySub(os: Os, mode: SecretsMode): string {
  const waiting = `${osName(os)} notification when a MigrationPlan waits on a target AppRafter checks`;
  if (mode === 'files') return waiting;
  if (mode === 'locked') return `${waiting}; not while AppRafter is locked`;
  return notifierLockPolicyCopy(mode);
}

/**
 * The close row's sub: what keeping the app open in the tray means, with the store's lock
 * timing as the caller reports it — the saved auto-lock is never read or clamped here.
 */
function closeSub(mode: SecretsMode, effectiveAutoLockMinutes: 5 | 10 | 30 | null): string {
  if (mode === 'files') return 'keep checking with the window closed';
  if (mode === 'locked') {
    return effectiveAutoLockMinutes === null
      ? 'keep checking with the window closed, until AppRafter locks (auto-lock timing is unavailable)'
      : `keep checking with the window closed, until AppRafter locks (after ${effectiveAutoLockMinutes} min without use)`;
  }
  return notifierLockPolicyCopy(mode);
}

/** Notifications: OS notifications, the tray badge and close-to-tray (D.5-h2). Presentational. */
export function NotificationsSection(p: NotificationsSectionProps) {
  const trayOff = p.trayAvailability !== 'available';
  const frozen = trayOff || p.busy === true;
  const trayWhy = p.trayAvailability === 'unavailable' ? TRAY_UNAVAILABLE : TRAY_UNKNOWN;
  return (
    <>
      <Eyebrow>Notifications</Eyebrow>
      <SettingRow
        label={NOTIFY_LABEL}
        sub={notifySub(p.os, p.mode)}
        disabled={p.busy === true}
        control={
          <Switch
            label={NOTIFY_LABEL}
            checked={p.settings.osNotify}
            disabled={p.busy === true}
            onChange={(osNotify) => p.onSave({ osNotify })}
          />
        }
      />
      <p className="settings-banner" role="note">
        {p.permissionNote ?? PERMISSION_UNCHECKED}
      </p>
      <SettingRow
        label={COUNT_LABEL}
        sub={trayOff ? trayWhy : COUNT_SUB}
        disabled={frozen}
        control={
          <Switch
            label={COUNT_LABEL}
            checked={p.settings.trayBadge}
            disabled={frozen}
            onChange={(trayBadge) => p.onSave({ trayBadge })}
          />
        }
      />
      <SettingRow
        label={CLOSE_LABEL}
        sub={trayOff ? trayWhy : closeSub(p.mode, p.effectiveAutoLockMinutes)}
        disabled={frozen}
        control={
          <Switch
            label={CLOSE_LABEL}
            checked={p.settings.closeToTray}
            disabled={frozen}
            onChange={(closeToTray) => p.onSave({ closeToTray })}
          />
        }
      />
    </>
  );
}
