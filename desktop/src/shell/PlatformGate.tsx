// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// app_info: nothing renders before its first answer (the window is still hidden), and a failure
// of that first read is shown as it is, under the title bar — on Windows the window has no
// decorations, so the bar is what moves it and closes it. The OS that bar is drawn for comes from
// the user agent there. Read again where it may have changed (state/platform.ts): after every
// authentication refusal, heard here; a later read that fails keeps what the first said, without
// the password field, and is logged. At the same known.os boundary the foreground
// notification-permission port (WI-995) is bound to WI-993's real typed client — macOS only —
// and, beside it, Windows's read-only port (WI-998) to that client's read alone: no ask ever
// leaves the page outside macOS, and on Windows an unlock reads nothing while a Settings open
// refreshes the real setting.
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { type ReactNode, useEffect, useMemo } from 'react';
import { ErrorPanel } from '../components/ErrorPanel';
import {
  noticePermissionIntroductionTake,
  noticePermissionRead,
  noticePermissionRequest,
  onAuthRefusal,
  uiErrorOf,
} from '../ipc/api';
import { DESKTOP_ERROR_CODES } from '../ipc/generated/errors';
import {
  type NoticePermissionPort,
  NoticePermissionPortContext,
  type WindowsNoticePermissionPort,
  WindowsNoticePermissionPortContext,
} from '../state/noticePermission';
import {
  appInfoQuery,
  osFromUserAgent,
  PlatformContext,
  rereadAppInfo,
  withoutStaleField,
} from '../state/platform';
import { ScreenShown } from './reveal';
import { TitleBar, Wordmark } from './TitleBar';

/** WI-993's real client, as the presentation port the UI surfaces consume. macOS only. */
const macNoticePermissionPort: NoticePermissionPort = {
  read: noticePermissionRead,
  request: noticePermissionRequest,
  // The native decision's own field is the boolean the port promises:
  // true — this call claimed the offer, introduce once now; false —
  // ineligible or already claimed.
  takeIntroduction: async () => (await noticePermissionIntroductionTake()).showIntroduction,
};

/**
 * Windows's read (WI-998): the same real client, holding the read alone — no request and no
 * introduction exist on this port, so an unlock, a toggle or a Settings open can arm nothing
 * and consume no marker. The ask surfaces stay bound to the macOS port, which is null here.
 */
const windowsNoticePermissionPort: WindowsNoticePermissionPort = {
  read: noticePermissionRead,
};

export function PlatformGate({ children }: { children: ReactNode }) {
  const client = useQueryClient();
  const info = useQuery(appInfoQuery);
  const { data, isStale, error } = info;
  const known = useMemo(
    () => (data === undefined ? undefined : withoutStaleField(data, isStale)),
    [data, isStale],
  );

  useEffect(
    () =>
      onAuthRefusal((refusal) =>
        rereadAppInfo(client, refusal.code === DESKTOP_ERROR_CODES.AUTH_UNAVAILABLE),
      ),
    [client],
  );

  const laterFailure = data !== undefined ? error : null;
  useEffect(() => {
    if (laterFailure !== null) console.error('app_info could not be read again:', laterFailure);
  }, [laterFailure]);

  if (info.isPending) return null;
  if (known === undefined) {
    return (
      <div className="app">
        <TitleBar os={osFromUserAgent(navigator.userAgent)}>
          <Wordmark />
        </TitleBar>
        <div className="app-error">
          <ErrorPanel error={uiErrorOf(info.error)} />
        </div>
        <ScreenShown />
      </div>
    );
  }
  return (
    <NoticePermissionPortContext.Provider
      value={known.os === 'macos' ? macNoticePermissionPort : null}
    >
      <WindowsNoticePermissionPortContext.Provider
        value={known.os === 'windows' ? windowsNoticePermissionPort : null}
      >
        <PlatformContext value={known}>{children}</PlatformContext>
      </WindowsNoticePermissionPortContext.Provider>
    </NoticePermissionPortContext.Provider>
  );
}
