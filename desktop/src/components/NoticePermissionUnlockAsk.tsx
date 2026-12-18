// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The first unlock's foreground ask (WI-995), over the shell's views while it stands: one short
// reason and an explicit Continue / Not now before any system prompt, shown only when the port
// is bound (PlatformGate binds WI-993's real client, macOS only), the saved notify switch is on,
// this session's first real lock→unlock has happened, the read answers `not_determined`, and the
// NATIVE take (WI-997) claims the once-per-installation offer for this very call: the shell
// judges every fact itself — route and bundle, the window, the lock, the saved switch inside
// the store's writer lock, the OS record — and only a durably claimed offer opens the panel, so
// Not now (or a quit, or an answer, or any refusal) keeps it away across restarts. The
// shell mounts WITH an unlock, so the component cannot watch the lock itself — LockGate hands
// the transition to the session and this takes it on mount (state/noticePermission); the app
// starting unlocked never takes one, and the switch's saved value is waited for before the
// decision. Everything else — a rerender, a wake, a polling event, a later lock/unlock, an
// already answered or unreadable permission — shows nothing here; the port is absent outside
// macOS and nothing asks anywhere else. The lock takes the panel away (LockGate suppresses the
// session), the notify switch going off makes it stale, Continue is guarded against duplicate
// clicks, and a read or answer that lands after its mount died — the lock unmounted the shell —
// or after the switch went off changes nothing.
import { type ReactNode, useCallback, useEffect, useRef, useState } from 'react';
import {
  useNoticePermissionPort,
  useNoticePermissionSessionHandle,
} from '../state/noticePermission';
import {
  noticePermissionAskExplanation,
  noticePermissionCouldNotAsk,
  noticePermissionNote,
} from '../state/noticePermissionCopy';
import { useSettings } from '../state/settings';
import { Button } from './Button';

export function NoticePermissionUnlockAsk(): ReactNode | null {
  const port = useNoticePermissionPort();
  const session = useNoticePermissionSessionHandle();
  const panel = session?.panel ?? null;
  const settings = useSettings();
  const osNotify = settings.data?.osNotify;

  // Answers that outlive this mount (the lock unmounts the shell mid-request or mid-read)
  // change nothing; a switch turned off while an answer was out silences it too.
  const alive = useRef(false);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);
  const osNotifyNow = useRef<boolean | undefined>(undefined);
  useEffect(() => {
    osNotifyNow.current = osNotify;
  }, [osNotify]);

  const readPermission = useCallback(() => {
    if (port === null) return;
    port
      .read()
      .then((state) => {
        if (!alive.current || osNotifyNow.current !== true) return;
        if (state !== 'not_determined') return;
        // The native take (WI-997) decides EVERYTHING — route and bundle,
        // this window's visibility, the lock, the saved switch (re-read
        // inside the store's writer lock at the claim), and the OS's own
        // record — and claims the once-per-installation offer only when
        // all of it holds. `showIntroduction` is true only for that one
        // durably claimed call; false on any refusal or an already claimed
        // installation, and a failed take proves nothing — either way this
        // mount stays silent and never asks.
        port
          .takeIntroduction()
          .then((showIntroduction) => {
            if (!alive.current || osNotifyNow.current !== true) return;
            if (showIntroduction) session?.openAsk();
          })
          .catch((error: unknown) =>
            console.error('notice permission introduction offer failed:', error),
          );
      })
      .catch((error: unknown) => console.error('notice permission read failed:', error));
  }, [port, session]);

  // The trigger decision, kept in a ref so the mount effect stays mount-only: the shell mounts
  // with the unlock, and only the gate knows whether an unlock is waiting. Unbound, the ask is
  // inert and spends nothing.
  const decide = useRef<() => void>(() => {});
  decide.current = () => {
    if (port === null || session === null) return;
    if (!session.takeUnlock()) return;
    // A cold unlock while the saved switch is still unread waits for it; resolved off,
    // unreadable spends the trigger in silence.
    if (settings.isPending) {
      setAwaitingSwitch(true);
      return;
    }
    if (osNotify === true) readPermission();
  };

  const [awaitingSwitch, setAwaitingSwitch] = useState(false);
  useEffect(() => {
    decide.current();
  }, []);

  useEffect(() => {
    if (!awaitingSwitch) return;
    if (settings.isPending) return;
    setAwaitingSwitch(false);
    if (osNotify === true) readPermission();
  }, [awaitingSwitch, settings.isPending, osNotify, readPermission]);

  // The notify switch going off makes a standing ask stale: it goes, and stays gone.
  useEffect(() => {
    if (osNotify === false) session?.suppress();
  }, [osNotify, session]);

  const onContinue = useCallback(() => {
    if (port === null || session === null) return;
    const shown = session.panel;
    if (shown?.kind !== 'ask' || shown.busy) return;
    session.setAskBusy(true);
    port
      .request()
      .then((outcome) => session.finishRequest(outcome))
      .catch((error: unknown) => {
        console.error('notice permission request failed:', error);
        session.requestFailed();
      });
  }, [port, session]);

  const onDismiss = useCallback(() => session?.closePanel(), [session]);

  if (panel === null) return null;
  if (panel.kind === 'ask') {
    return (
      <div className="shell-notice" role="note">
        <span>{noticePermissionAskExplanation()}</span>{' '}
        <Button variant="primary" size={26} pending={panel.busy} onClick={onContinue}>
          Continue
        </Button>{' '}
        <Button size={26} onClick={onDismiss}>
          Not now
        </Button>
      </div>
    );
  }
  return (
    <div className="shell-notice" role="note">
      <span>
        {panel.note === null ? noticePermissionCouldNotAsk() : noticePermissionNote(panel.note)}
      </span>{' '}
      <Button size={26} onClick={onDismiss}>
        Close
      </Button>
    </div>
  );
}
