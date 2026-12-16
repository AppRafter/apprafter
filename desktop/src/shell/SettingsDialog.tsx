// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Settings (spec §4.6, brief §3), with the rows there is something behind: the theme; Live data —
// the open views' refresh and its minimized pause (D.5-h2; LiveDataSection), the pause offered
// only while the window-visibility store holds a snapshot that answers minimized as a boolean;
// Lock — how the app locks, and a row that leads to the Security page, where the target store's
// own protection is (WI-476; LockSettings); Notifications — the one approval switch, saved
// through the shared settings mutation, its permission note only what has been checked, and —
// for macOS, whose client the gate binds (WI-993; WI-995) — the switch's own off→on save, succeeded, as the one
// explicit gesture that may lead to the macOS request, with no second app confirmation, while
// Windows's bound read-only port (WI-998) refreshes the real setting per open and can neither
// request nor introduce; Tray —
// the tray
// icon's badge and close-to-tray (WI-901/952; TraySettings), from the tray owner's one shared
// read, with the saved preferences shown whatever the capability says and no write on a
// capability change; the versions and links. The toolchain opens
// beside Settings, never in its panel: its layer then covers the window and makes Settings
// inert, and Esc closes it only. Opening Settings reads app_info again: a session watch that
// answered late, the authentication Rust found since, a store locked or put back in files from
// a terminal.
import { useQueryClient } from '@tanstack/react-query';
import { useEffect, useState } from 'react';
import { Button } from '../components/Button';
import { ErrorPanel } from '../components/ErrorPanel';
import { Eyebrow } from '../components/Eyebrow';
import {
  ArrowSquareOutIcon,
  ArrowsClockwiseIcon,
  BookOpenIcon,
  DesktopIcon,
  GithubLogoIcon,
  GlobeSimpleIcon,
  MoonIcon,
  SunIcon,
  WrenchIcon,
} from '../components/icons';
import { Modal } from '../components/Modal';
import { SegmentedControl, type SegmentOption } from '../components/SegmentedControl';
import { SettingRow } from '../components/SettingRow';
import { uiErrorOf } from '../ipc/api';
import type { Settings } from '../ipc/generated/Settings';
import type { Theme } from '../ipc/generated/Theme';
import type { UpdateCheck } from '../ipc/generated/UpdateCheck';
import { ToolchainPanel } from '../screens/toolchain/ToolchainPanel';
import {
  useNoticePermissionPort,
  useNoticePermissionSettingsFlow,
  useWindowsNoticePermissionPort,
  useWindowsNoticePermissionStatus,
} from '../state/noticePermission';
import { settingsPermissionNote } from '../state/noticePermissionCopy';
import { osName, rereadAppInfo, usePlatform } from '../state/platform';
import { useSaveSettings, useSettings } from '../state/settings';
import { trayCapabilityOf, useTrayInfo } from '../state/tray';
import { type UpdaterStatus, useUpdater } from '../state/updater';
import { useWindowVisibility } from '../state/windowVisibility';
import { LINKS, openLink } from './links';
import { LiveDataSection } from './settings/LiveDataSection';
import { LockSettings } from './settings/LockSettings';
import { NotificationsSection } from './settings/NotificationsSection';
import { TraySettings } from './settings/TraySettings';
import { ThisComputerRow } from './ThisComputer';

const THEMES = [
  { value: 'system', label: 'System', icon: DesktopIcon },
  { value: 'light', label: 'Light', icon: SunIcon },
  { value: 'dark', label: 'Dark', icon: MoonIcon },
] as const satisfies readonly SegmentOption<Theme>[];

export interface SettingsDialogProps {
  readonly onClose: () => void;
  /** Settings' Security row: the shell closes Settings and shows the Security page (WI-476). */
  readonly onSecurity: () => void;
}

export function SettingsDialog({ onClose, onSecurity }: SettingsDialogProps) {
  const settings = useSettings();
  const client = useQueryClient();
  useEffect(() => rereadAppInfo(client, false), [client]);
  const [tools, setTools] = useState(false);
  return (
    <>
      <Modal title="Settings" width={620} onClose={onClose} dismissOnBackdrop>
        {settings.isPending ? null : settings.isError ? (
          <ErrorPanel error={uiErrorOf(settings.error)} />
        ) : (
          <SettingsBody
            settings={settings.data}
            onToolchain={() => setTools(true)}
            onSecurity={onSecurity}
          />
        )}
      </Modal>
      {tools && <ToolchainPanel onClose={() => setTools(false)} />}
    </>
  );
}

function SettingsBody({
  settings,
  onToolchain,
  onSecurity,
}: {
  settings: Settings;
  onToolchain: () => void;
  onSecurity: () => void;
}) {
  const info = usePlatform();
  const save = useSaveSettings();
  const updater = useUpdater();
  // The notification permission (WI-995, WI-998): the row's note is the live status once the
  // gate has bound a port — the Mac client (with its one explicit ask behind the off→on save) or
  // Windows's read-only one (the read alone; the switch is the plain save and nothing can be
  // asked or introduced) — refreshed by every open of this dialog, so an authorization changed
  // outside shows next time. With no port, exactly the words below.
  const port = useNoticePermissionPort();
  const notify = useNoticePermissionSettingsFlow(port, settings.osNotify, save);
  const windowsPort = useWindowsNoticePermissionPort();
  const windowsStatus = useWindowsNoticePermissionStatus(windowsPort);
  const permissionStatus =
    info.os === 'macos' && port !== null
      ? notify.status
      : info.os === 'windows' && windowsPort !== null
        ? windowsStatus
        : null;
  // The tray capability, from the tray owner's one shared read (state/tray.ts): passive, so
  // the dialog can never fetch or listen for the tray itself — a dialog that opens before the
  // owner's first answer honestly shows "not been checked", and a failed read says why.
  const tray = useTrayInfo();
  // The minimize capability, as the store reports it: reported only while a snapshot answers
  // minimized as a boolean (false included); no snapshot or a null answer stays unknown, and
  // nothing here ever says unsupported.
  const visibility = useWindowVisibility();
  const minimizeReporting =
    visibility !== null && visibility.minimized !== null ? 'reported' : 'unknown';

  return (
    <div className="settings">
      {info.settingsNotice !== null && (
        <p className="settings-banner" role="note">
          {info.settingsNotice}
        </p>
      )}

      <Eyebrow>Appearance</Eyebrow>
      <SettingRow
        label="Theme"
        sub={`System follows the ${osName(info.os)} appearance.`}
        control={
          <SegmentedControl
            ariaLabel="Theme"
            value={settings.theme}
            options={THEMES}
            onChange={(theme) => save({ theme })}
          />
        }
      />

      <LiveDataSection
        settings={settings}
        mode={info.secrets.mode}
        minimizeReporting={minimizeReporting}
        onSave={save}
      />

      <LockSettings settings={settings} onOpenSecurity={onSecurity} />

      <NotificationsSection
        settings={settings}
        os={info.os}
        mode={info.secrets.mode}
        permissionNote={settingsPermissionNote(info.os, permissionStatus)}
        onSave={notify.onSave}
      />

      <TraySettings
        settings={settings}
        mode={info.secrets.mode}
        capability={trayCapabilityOf(tray)}
        onSave={save}
      />

      <Eyebrow>About</Eyebrow>
      <SettingRow
        label={`AppRafter Desktop ${info.desktopVersion} · core ${info.coreVersion}`}
        control={
          <>
            <Button size={28} icon={GlobeSimpleIcon} onClick={() => openLink(LINKS.website)}>
              Website
            </Button>
            <Button size={28} icon={BookOpenIcon} onClick={() => openLink(LINKS.docs)}>
              Docs
            </Button>
            <Button size={28} icon={GithubLogoIcon} onClick={() => openLink(LINKS.github)}>
              GitHub
            </Button>
          </>
        }
      />
      <UpdatesRow
        status={updater.status}
        onCheck={updater.check}
        onInstall={(c) => void updater.install(c)}
      />
      <ThisComputerRow />
      <SettingRow
        label="Toolchain"
        sub="kubectl, helm, restic, git, ssh and cue on this computer."
        control={
          <Button size={28} icon={WrenchIcon} onClick={onToolchain}>
            Show
          </Button>
        }
      />
    </div>
  );
}

function UpdatesRow({
  status,
  onCheck,
  onInstall,
}: {
  status: UpdaterStatus;
  onCheck: () => Promise<void>;
  onInstall: (check: UpdateCheck) => void;
}) {
  if (status.kind === 'idle') {
    return (
      <SettingRow
        label="Updates"
        sub="Check GitHub Releases for a newer AppRafter Desktop version."
        control={
          <Button size={28} icon={ArrowsClockwiseIcon} onClick={() => void onCheck()}>
            Check for updates
          </Button>
        }
      />
    );
  }
  if (status.kind === 'checking') {
    return (
      <SettingRow
        label="Updates"
        sub="Checking the Desktop release feed…"
        control={
          <Button size={28} icon={ArrowsClockwiseIcon} pending>
            Checking…
          </Button>
        }
      />
    );
  }
  if (status.kind === 'error') {
    const canRetryInstall = status.lastCheck?.available && status.lastCheck.canAutoInstall;
    return (
      <SettingRow
        label="Updates"
        sub={status.error.message}
        control={
          <>
            <Button
              size={28}
              icon={ArrowsClockwiseIcon}
              onClick={() =>
                canRetryInstall && status.lastCheck ? onInstall(status.lastCheck) : void onCheck()
              }
            >
              Retry
            </Button>
            <Button size={28} icon={ArrowSquareOutIcon} onClick={() => openLink(LINKS.download)}>
              Download page
            </Button>
          </>
        }
      />
    );
  }
  if (status.kind === 'installing') {
    return (
      <SettingRow
        label="Updates"
        sub={`Downloading and verifying AppRafter Desktop ${status.check.latestVersion ?? ''}…`}
        control={
          <Button size={28} variant="primary" icon={ArrowsClockwiseIcon} pending>
            Installing…
          </Button>
        }
      />
    );
  }
  if (status.kind === 'installed') {
    return (
      <SettingRow
        label="Updates"
        sub={
          status.result.relaunching
            ? `Updated to ${status.result.installedVersion}. Restarting…`
            : `Updated to ${status.result.installedVersion}. Restart AppRafter Desktop to finish.`
        }
        control={
          <Button size={28} icon={ArrowSquareOutIcon} onClick={() => openLink(LINKS.download)}>
            Download page
          </Button>
        }
      />
    );
  }

  const { check } = status;
  if (!check.available || !check.latestVersion) {
    return (
      <SettingRow
        label="Updates"
        sub={check.message ?? 'You are running the latest version.'}
        control={
          <Button size={28} icon={ArrowsClockwiseIcon} onClick={() => void onCheck()}>
            Check again
          </Button>
        }
      />
    );
  }

  const availableSub = check.message
    ? `Version ${check.latestVersion} is available. ${check.message}`
    : `Version ${check.latestVersion} is available.`;

  if (check.canAutoInstall) {
    return (
      <SettingRow
        label="Updates"
        sub={availableSub}
        control={
          <>
            <Button
              size={28}
              variant="primary"
              icon={ArrowsClockwiseIcon}
              onClick={() => onInstall(check)}
            >
              Install & restart
            </Button>
            <Button size={28} icon={ArrowSquareOutIcon} onClick={() => openLink(LINKS.download)}>
              Download page
            </Button>
          </>
        }
      />
    );
  }

  return (
    <SettingRow
      label="Updates"
      sub={availableSub}
      control={
        <>
          <Button size={28} icon={ArrowSquareOutIcon} onClick={() => openLink(LINKS.download)}>
            Open download page
          </Button>
          <Button size={28} icon={ArrowsClockwiseIcon} onClick={() => void onCheck()}>
            Check again
          </Button>
        </>
      }
    />
  );
}
