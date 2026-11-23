// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Settings › Notifications (WI-985): the one approval row — an OS notification when a
// MigrationPlan waits, saved through the caller's onSave like every other Settings row. Pure
// presentation: the OS prop only names the OS (osName), the permission note is the caller's
// words — never probed or requested here (WI-984 owns asking and showing what the OS allows) —
// and the secrets mode only picks which already-approved sentence (notifierCopy) the row shows.
// The tray rows are TraySettings's alone (WI-985): nothing here queries, claims or acts on the
// tray, the lock, a permission or a delivery.
import type { ReactNode } from 'react';
import { Eyebrow } from '../../components/Eyebrow';
import { SettingRow } from '../../components/SettingRow';
import { Switch } from '../../components/Switch';
import type { Os } from '../../ipc/generated/Os';
import type { SecretsMode } from '../../ipc/generated/SecretsMode';
import type { Settings } from '../../ipc/generated/Settings';
import { notifierLockPolicyCopy } from '../../state/notifierCopy';
import { osName } from '../../state/platform';

export interface NotificationsSectionProps {
  readonly settings: Settings;
  /** The OS, for the static name in the notify row's sub; never a platform probe. */
  readonly os: Os;
  /** The target store's secrets mode: which standing policy sentence the row shows. */
  readonly mode: SecretsMode;
  /** The permission state in the caller's words, under the row; null: not checked yet (WI-984). */
  readonly permissionNote: ReactNode | null;
  readonly onSave: (change: Partial<Settings>) => void;
  /** While a save is in flight the actual control is frozen, not only dimmed. */
  readonly busy?: boolean;
}

const NOTIFY_LABEL = 'Notify about new approvals';
const PERMISSION_UNCHECKED = 'Notification permission has not been checked.';

/** The notify row's sub: what an OS notification means, and where the store pauses it. */
function notifySub(os: Os, mode: SecretsMode): string {
  const waiting = `${osName(os)} notification when a MigrationPlan waits on a target AppRafter checks`;
  if (mode === 'files') return waiting;
  if (mode === 'locked') return `${waiting}; not while AppRafter is locked`;
  return notifierLockPolicyCopy(mode);
}

/** Notifications: the approval row (WI-985). Presentational. */
export function NotificationsSection(p: NotificationsSectionProps) {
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
    </>
  );
}
