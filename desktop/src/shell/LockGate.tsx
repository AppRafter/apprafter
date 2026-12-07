// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Locked, the app is the title bar and the lock screen, and nothing else: the shell (its tabs,
// dialogs, toasts) is unmounted, and the cluster data it read leaves the query cache. Every lock
// reads app_info again, the password field withheld until it answers: Rust forgets a missing
// polkit agent on each lock, so the field the last unlock used may answer `use_system_prompt`
// now. The withholding starts in the very render that shows the lock (LockedScreen), not when
// the re-read's news reaches the PlatformGate a task later: the old field is never painted, nor
// focused. Unlocked, the shell renders, and the owner's activity restarts Rust's idle timer at
// most once per ACTIVITY_INTERVAL_MS. Rust ends every operation subscription on each transition;
// the operations store forgets them, and after an unlock follows again what is still followed.
//
// The store can change while locked — a terminal's `lock on` or `lock off`, a store root others
// can now change — and the shell, which follows it while unlocked, is unmounted (D.4a F17). So
// while locked the gate reads app_info again when the window gains the focus, the field being
// typed into kept meanwhile, and when Rust says the store changed (STORE_CHANGED), the field
// withheld until app_info answers: what it answers is in question. Every unlock reads it again
// too, before the shell follows anything, so the first views after it are not what the lock
// screen was shown. Unlocked, interaction inside the tray close notice's modal layer stays out
// of the activity above: answering the notice's close is not use of the app, and the close it
// answers must not reset the idle timer (WI-911).
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { type ReactNode, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { ErrorPanel } from '../components/ErrorPanel';
import { activity, IpcError, uiErrorOf } from '../ipc/api';
import { onStoreChanged } from '../ipc/events';
import { DESKTOP_ERROR_CODES } from '../ipc/generated/errors';
import type { LockState } from '../ipc/generated/LockState';
import { sessionLocked } from '../ipc/lifecycle';
import { clearLive, reattachAll } from '../ipc/operations';
import { ACTIVITY_INTERVAL_MS, dropUnlockedData, useLockState } from '../state/lock';
import {
  NoticePermissionSessionContext,
  useNoticePermissionSession,
} from '../state/noticePermission';
import {
  appInfoQuery,
  PlatformContext,
  rereadAppInfo,
  usePlatform,
  withoutStaleField,
} from '../state/platform';
import { SessionResumeContext, useSessionResume } from '../state/sessionResume';
import { LockScreen } from './LockScreen';
import { ScreenShown } from './reveal';
import { TitleBar, Wordmark } from './TitleBar';

export interface LockGateProps {
  children: ReactNode;
  /** The clock the activity pings are throttled by; tests pass their own. */
  now?: () => number;
}

/**
 * Whether an event landed in the tray close notice's whole modal layer. The notice (the shell's
 * `[data-tray-close-notice]`, WI-907) answers the native close, and answering it is not
 * activity: the close must not extend the idle deadline. The marker alone is not the scope —
 * Esc lands on the panel when the focus is parked there, and the backdrop is the layer itself,
 * both outside the marker — so the check goes from where the event happened up to the
 * enclosing `.modal-layer` (ModalFrame's layer, the innermost one the event sat in) and holds
 * only when that layer is the notice's. Every dialog sits in its own layer: events outside any
 * layer, and in layers without the notice, stay ordinary activity.
 */
function inTrayNoticeLayer(target: EventTarget | null): boolean {
  if (!(target instanceof Element)) return false;
  const layer = target.closest('.modal-layer');
  return layer !== null && layer.querySelector('[data-tray-close-notice]') !== null;
}

export function LockGate({ children, now = Date.now }: LockGateProps) {
  const { os } = usePlatform();
  const client = useQueryClient();
  const lock = useLockState();
  const locked = lock.data?.locked;
  const reason = lock.data?.reason;
  // The notification-permission ask's session (WI-995): the gate is the one component mounted
  // across locks, so its one unlock trigger and its standing panel live here.
  const noticeSession = useNoticePermissionSession();
  const sessionResume = useSessionResume();

  // Whether the lock on screen came from the unlocked app, decided in the render that shows it:
  // the layout effect below then asks app_info again, and the field waits for that answer.
  const [seen, setSeen] = useState({ locked, afterUnlocked: false });
  let afterUnlocked = seen.afterUnlocked;
  if (seen.locked !== locked) {
    afterUnlocked = locked === true && seen.locked === false;
    setSeen({ locked, afterUnlocked });
  }

  // Transitions, not events: the unlock's answer and its event change nothing twice. A layout
  // effect, so it runs before the shell's own (passive) effects in the commit that mounts it:
  // what the shell follows as it mounts is not ended and followed again — and before the lock
  // screen paints, so a field from before the lock is never seen.
  const previous = useRef<boolean | undefined>(undefined);
  useLayoutEffect(() => {
    if (locked === undefined) return;
    if (locked && reason !== 'idle' && reason !== 'os_session') {
      sessionResume.clear();
    }
    const before = previous.current;
    previous.current = locked;
    if (before === undefined || before === locked) return;
    clearLive();
    if (locked) {
      // Every screen of the session is gone (ipc/lifecycle.ts): what they started is cancelled or
      // discarded — refused as locked, since Rust has done it already — and a plan that ends
      // after the unlock shows at the app level.
      sessionLocked();
      dropUnlockedData(client);
      rereadAppInfo(client, true);
      // The notification-permission ask is foreground UI of the unlocked app (WI-995): a lock
      // takes it away mid-request or mid-ask, without re-arming the session's one trigger.
      noticeSession.suppress();
    } else {
      // What the lock screen was shown may be old (D.4a F17, P-6): read before anything follows.
      rereadAppInfo(client, false);
      reattachAll();
      // The shell mounts with this same commit and cannot observe the transition itself (WI-995):
      // the ask's one trigger waits here for its mounted taker.
      noticeSession.unlockHappened();
    }
  }, [locked, reason, client, noticeSession, sessionResume]);

  // While locked, the store as the lock screen shows it follows the store (D.4a F17); unlocked,
  // the shell does this. The cleanup runs on the unlock and on the quit.
  useEffect(() => {
    if (locked !== true) return;
    const focus = getCurrentWindow().onFocusChanged(({ payload: focused }) => {
      if (focused) rereadAppInfo(client, false);
    });
    const store = onStoreChanged(() => rereadAppInfo(client, true));
    return () => {
      for (const listening of [focus, store]) {
        listening
          .then((off) => off())
          .catch((error: unknown) => console.error('unlisten failed:', error));
      }
    };
  }, [locked, client]);

  useEffect(() => {
    if (locked !== false) return;
    let last = Number.NEGATIVE_INFINITY;
    const ping = (event: Event) => {
      // An answer to the tray close notice (its button, Esc on the panel, its backdrop, a wheel
      // over it) is not activity; anything outside that one layer, and everything once it is
      // gone, counts as before.
      if (inTrayNoticeLayer(event.target)) return;
      const at = now();
      if (at - last < ACTIVITY_INTERVAL_MS) return;
      last = at;
      activity().catch((error: unknown) => {
        // A lock that landed just before: the gate refuses the ping, and that is expected.
        if (!(error instanceof IpcError && error.error.code === DESKTOP_ERROR_CODES.LOCKED)) {
          console.error('activity failed:', error);
        }
      });
    };
    window.addEventListener('pointerdown', ping, true);
    window.addEventListener('keydown', ping, true);
    // Reading a long page is activity too; passive, so the listener never holds a scroll up.
    window.addEventListener('wheel', ping, { capture: true, passive: true });
    return () => {
      window.removeEventListener('pointerdown', ping, true);
      window.removeEventListener('keydown', ping, true);
      window.removeEventListener('wheel', ping, { capture: true });
    };
  }, [locked, now]);

  if (lock.isPending) return null;
  if (lock.isError) {
    return (
      <div className="app">
        <TitleBar os={os}>
          <Wordmark />
        </TitleBar>
        <div className="app-error">
          <ErrorPanel error={uiErrorOf(lock.error)} />
        </div>
        <ScreenShown />
      </div>
    );
  }
  if (lock.data.locked) {
    return (
      <div className="app">
        <TitleBar os={os}>
          <Wordmark />
        </TitleBar>
        <LockedScreen state={lock.data} afterUnlocked={afterUnlocked} />
        <ScreenShown />
      </div>
    );
  }
  return (
    <SessionResumeContext.Provider value={sessionResume}>
      <NoticePermissionSessionContext.Provider value={noticeSession}>
        {children}
      </NoticePermissionSessionContext.Provider>
    </SessionResumeContext.Provider>
  );
}

/**
 * The lock screen, without the password field until app_info has answered since it was shown,
 * when the lock came from the unlocked app (`afterUnlocked`): what the PlatformGate holds is
 * from before the lock until then. Mounted in the commit that shows the lock, before the gate's
 * layout effect asks app_info again, so its observer counts that read; a read that fails counts
 * too, and the PlatformGate then withholds the field itself. A lock the app starts in shows what
 * app_info has just said.
 */
function LockedScreen({ state, afterUnlocked }: { state: LockState; afterUnlocked: boolean }) {
  const info = usePlatform();
  // Only to hear the read land: the PlatformGate's own observer does the reading.
  const { isFetchedAfterMount } = useQuery({ ...appInfoQuery, enabled: false });
  const shown = useMemo(
    () => withoutStaleField(info, afterUnlocked && !isFetchedAfterMount),
    [info, afterUnlocked, isFetchedAfterMount],
  );
  return (
    <PlatformContext value={shown}>
      <LockScreen state={state} />
    </PlatformContext>
  );
}
