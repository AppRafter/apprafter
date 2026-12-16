// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The notification-permission presentation port (WI-995) over WI-993's typed commands: the UI
// never sees a wire name — the real client (noticePermissionRead / noticePermissionRequest, with
// the generated NoticePermission / NoticePermissionOutcome) is bound to this port at
// PlatformGate's known.os boundary, macOS only; everywhere else the port is absent and every
// ask surface stays exactly as before WI-995. Windows is the one exception, and it is read-only
// (WI-998): beside the Mac port the gate binds a Windows port holding the read alone, so
// Settings can show what the OS records — an open can never request, introduce or toast, and
// an unlock still reads nothing. Nothing here invokes, names a command, or falls back
// permissively.
//
// The first-unlock ask is one session-scoped trigger held by the LockGate (the one component
// mounted across locks) and handed down through NoticePermissionSessionContext: the shell mounts
// WITH an unlock and cannot observe the transition itself, so the gate records it
// (unlockHappened) and the mounted ask takes it (takeUnlock), spending the session's one trigger
// however the saved switch, the port and the read then decide. A rerender, a wake, a polling
// event, the app starting unlocked and every later lock/unlock cannot auto-prompt; a lock takes
// a standing panel away (suppress) without re-arming the trigger, and StrictMode's double mount
// neither revives nor doubles any of it. No module state: every mounted gate holds its own.

import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useReducer,
  useRef,
  useState,
} from 'react';
import type { NoticePermission } from '../ipc/generated/NoticePermission';
import type { NoticePermissionOutcome } from '../ipc/generated/NoticePermissionOutcome';
import type { Settings } from '../ipc/generated/Settings';

/**
 * What the OS records about AppRafter's own notification authorization: the generated wire union
 * itself (WI-993) — `unsupported` covers the platforms the Mac flow does not; `quiet` and
 * `unknown` permit no grant claim (noticePermissionCopy).
 */
export type NoticePermissionState = NoticePermission;

/** The explicit request's answer: whether macOS was actually asked, and what it now reports. */
export type NoticePermissionRequestOutcome = NoticePermissionOutcome;

/**
 * The presentation port. A read never asks; only `request` may, and only the eligible
 * foreground gestures of WI-995 call it. PlatformGate binds WI-993's real client, macOS only.
 * `takeIntroduction` is WI-997's once-per-installation offer, decided NATIVELY: `true` only when
 * THIS call durably claimed the offer — the native decision found the route and bundle
 * eligible, the MAIN window visible and unlocked, the `osNotify` preference on (re-read inside
 * the store's writer lock), and the OS record `not_determined`, and the claim was persisted.
 * `false` on ineligibility or already claimed; a take that errors proves nothing either way.
 * Persistence beside the app's own settings, never an authorization fact.
 */
export interface NoticePermissionPort {
  read(): Promise<NoticePermissionState>;
  request(): Promise<NoticePermissionRequestOutcome>;
  takeIntroduction(): Promise<boolean>;
}

/** Provided by the gate for macOS (the real WI-993 client); null everywhere else. */
export const NoticePermissionPortContext = createContext<NoticePermissionPort | null>(null);

export function useNoticePermissionPort(): NoticePermissionPort | null {
  return useContext(NoticePermissionPortContext);
}

// The first-unlock ask's panel, as the gate holds it.

export interface NoticePermissionAskPanel {
  readonly kind: 'ask';
  /** A request is in flight; Continue is pending and the guard drops further clicks. */
  readonly busy: boolean;
}

/**
 * The panel after the request came back: `note` is the state to show a sentence for (denied,
 * quiet, unknown), null when macOS was never really asked (asked false, or the request failed).
 */
export interface NoticePermissionOutcomePanel {
  readonly kind: 'outcome';
  readonly note: NoticePermissionState | null;
}

export type NoticePermissionPanel = NoticePermissionAskPanel | NoticePermissionOutcomePanel;

/**
 * The gate's own notification-permission session: the one unlock trigger and the standing panel.
 * Mounted once, above the shell, across every lock (shell/LockGate).
 */
export interface NoticePermissionSessionHandle {
  /** The standing panel, or null. */
  readonly panel: NoticePermissionPanel | null;
  /** The gate, on its own lock→unlock transition: the event waits for its mounted taker. */
  unlockHappened(): void;
  /**
   * The mounted ask, on mount: takes the waiting unlock, spending the session's one trigger on
   * it — true once ever, whatever the saved switch, the port or the read then decide. A later
   * transition is taken and dropped.
   */
  takeUnlock(): boolean;
  openAsk(): void;
  setAskBusy(busy: boolean): void;
  /** The request answered; an authorized ask closes, an unanswered one says so, denied explains. */
  finishRequest(outcome: NoticePermissionRequestOutcome): void;
  /** The request rejected: the ask gives way to the honest could-not-ask words. */
  requestFailed(): void;
  closePanel(): void;
  /** A lock (or the notify switch going off) takes the panel away; the trigger stays spent. */
  suppress(): void;
}

interface SessionState {
  readonly unlockConsumed: boolean;
  readonly pendingUnlock: boolean;
  readonly panel: NoticePermissionPanel | null;
}

const INITIAL: SessionState = { unlockConsumed: false, pendingUnlock: false, panel: null };

/**
 * The gate's own notification-permission session. The state sits in a ref the actions read and
 * write immediately: the gate records the unlock in its layout effect, and the shell's mount
 * effects of that same commit must take it without waiting for a re-render — a plain useState
 * would answer them with the commit's stale snapshot. The handle itself is rebuilt every render:
 * the gate's `children` element is stable, so only a changed context value re-renders the ask —
 * a panel change with the same handle would leave the ask painting a panel that is gone.
 */
export function useNoticePermissionSession(): NoticePermissionSessionHandle {
  const state = useRef<SessionState>(INITIAL);
  const rerender = useReducer((n: number) => n + 1, 0)[1];
  const set = useCallback((next: SessionState) => {
    if (state.current === next) return;
    state.current = next;
    rerender();
  }, []);
  return {
    get panel() {
      return state.current.panel;
    },
    unlockHappened() {
      set(state.current.pendingUnlock ? state.current : { ...state.current, pendingUnlock: true });
    },
    takeUnlock() {
      if (!state.current.pendingUnlock) return false;
      const hadTrigger = !state.current.unlockConsumed;
      set({ ...state.current, pendingUnlock: false, unlockConsumed: true });
      return hadTrigger;
    },
    openAsk() {
      set(
        state.current.panel?.kind === 'ask'
          ? state.current
          : { ...state.current, panel: { kind: 'ask', busy: false } },
      );
    },
    setAskBusy(busy) {
      const panel = state.current.panel;
      set(
        panel?.kind === 'ask' && panel.busy !== busy
          ? { ...state.current, panel: { kind: 'ask', busy } }
          : state.current,
      );
    },
    finishRequest(outcome) {
      if (state.current.panel === null) return;
      if (outcome.asked && outcome.state === 'authorized') {
        set({ ...state.current, panel: null });
        return;
      }
      const note =
        outcome.asked &&
        (outcome.state === 'denied' || outcome.state === 'quiet' || outcome.state === 'unknown')
          ? outcome.state
          : null;
      set({ ...state.current, panel: { kind: 'outcome', note } });
    },
    requestFailed() {
      set(
        state.current.panel === null
          ? state.current
          : { ...state.current, panel: { kind: 'outcome', note: null } },
      );
    },
    closePanel() {
      set(state.current.panel === null ? state.current : { ...state.current, panel: null });
    },
    suppress() {
      set(state.current.panel === null ? state.current : { ...state.current, panel: null });
    },
  };
}

/** Provided by the gate; null where no gate hosts the ask (the ask then shows nothing). */
export const NoticePermissionSessionContext = createContext<NoticePermissionSessionHandle | null>(
  null,
);

export function useNoticePermissionSessionHandle(): NoticePermissionSessionHandle | null {
  return useContext(NoticePermissionSessionContext);
}

// Settings › Notifications: the read-only status (refreshed by each open of the dialog, which is
// one mount) and the explicit off→on opt-in.

/** What the dialog shows of the permission: the last read, or why there is none. */
export interface NoticePermissionStatus {
  /** The last read's answer; null while nothing has answered (no port, or still reading). */
  readonly state: NoticePermissionState | null;
  /** The last read rejected: the note may claim nothing. */
  readonly failed: boolean;
  /** The opt-in request is in flight (after a successful off→on save). */
  readonly asking: boolean;
}

const IDLE_STATUS: NoticePermissionStatus = { state: null, failed: false, asking: false };

export interface NoticePermissionSettingsFlow {
  readonly status: NoticePermissionStatus;
  /** The dialog's save, wrapped: an explicit off→on gesture arms the opt-in behind it. */
  readonly onSave: (change: Partial<Settings>) => void;
}

/**
 * The Settings surface (WI-995): reads the permission once per mount — the dialog mounts for
 * every open, so the status the row shows is refreshed when the owner opens Settings, and an
 * authorization granted outside (System Settings) shows on the next open. The switch's off→on
 * is the explicit gesture: the wrapped save passes this exact save's own success callback
 * (useSaveSettings' `onSaved` — not a scan of the shared mutation cache, where another save's
 * success could stand in for this one; a refused save calls it never, and a dialog closed or a
 * lock that took it before the answer drops the gesture with it), and only then — read first,
 * and only a still `not_determined` state — goes to `request`. No second app confirmation runs
 * before macOS's own prompt, and a known answered state stays its hand.
 */
export function useNoticePermissionSettingsFlow(
  port: NoticePermissionPort | null,
  shownOsNotify: boolean | undefined,
  save: (change: Partial<Settings>, onSaved?: (saved: Settings) => void) => void,
): NoticePermissionSettingsFlow {
  const [status, setStatus] = useState<NoticePermissionStatus>(IDLE_STATUS);
  const alive = useRef(false);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);
  const statusRef = useRef(status);
  useEffect(() => {
    statusRef.current = status;
  }, [status]);

  // The read-only status: one read per mount of the dialog (each open refreshes it).
  useEffect(() => {
    if (port === null) return;
    let reading = true;
    port
      .read()
      .then((state) => {
        if (reading && alive.current) setStatus({ state, failed: false, asking: false });
      })
      .catch((error: unknown) => {
        console.error('notice permission read failed:', error);
        if (reading && alive.current) setStatus((s) => ({ ...s, failed: true }));
      });
    return () => {
      reading = false;
    };
  }, [port]);

  const optIn = useRef<() => void>(() => {});
  optIn.current = () => {
    if (port === null) return;
    void (async () => {
      // A state the dialog already knows needs no second read; only a not-yet-determined one asks.
      let state = statusRef.current.failed ? null : statusRef.current.state;
      if (state === null) {
        try {
          state = await port.read();
        } catch (error) {
          console.error('notice permission read failed:', error);
          if (alive.current) setStatus((s) => ({ ...s, failed: true }));
          return;
        }
        if (alive.current) setStatus({ state, failed: false, asking: false });
      }
      if (state !== 'not_determined' || !alive.current) return;
      setStatus((s) => ({ ...s, asking: true }));
      try {
        const outcome = await port.request();
        if (alive.current) setStatus({ state: outcome.state, failed: false, asking: false });
      } catch (error) {
        console.error('notice permission request failed:', error);
        if (alive.current) setStatus((s) => ({ ...s, asking: false, failed: true }));
      }
    })();
  };

  const onSave = useCallback(
    (change: Partial<Settings>) => {
      if (port !== null && shownOsNotify === false && change.osNotify === true) {
        save(change, () => optIn.current());
        return;
      }
      save(change);
    },
    [port, shownOsNotify, save],
  );

  return { status, onSave };
}

// The Windows Settings surface (WI-998): a read-only port beside the Mac one — the real client's
// read alone. No request and no introduction exist here: the platform has no ask behind the read,
// so an unlock, a toggle, an open or a reopen can arm nothing, prompt nothing and consume no
// once-per-installation marker.

/**
 * Windows's read-only Settings port (WI-998), bound by the gate where the macOS port stays null:
 * `read` is WI-993's real typed client (`notice_permission_read`), whose Windows implementation
 * is the sender's own identity-before-setting capability. Nothing else is on the interface —
 * there is no `request` to call and no introduction to take.
 */
export interface WindowsNoticePermissionPort {
  readonly read: () => Promise<NoticePermissionState>;
}

/** Provided by the gate for Windows (the real read); null everywhere else. */
export const WindowsNoticePermissionPortContext = createContext<WindowsNoticePermissionPort | null>(
  null,
);

export function useWindowsNoticePermissionPort(): WindowsNoticePermissionPort | null {
  return useContext(WindowsNoticePermissionPortContext);
}

/**
 * Windows's Settings status (WI-998): one read per mount of the dialog — the same cadence as the
 * Mac flow, so every open refreshes the real answer and deny→enable→revoked shows truthfully
 * with no restart — and nothing else. `asking` is never set: this port has no request to make.
 * A failed read says so (`failed`) and claims nothing.
 */
export function useWindowsNoticePermissionStatus(
  port: WindowsNoticePermissionPort | null,
): NoticePermissionStatus {
  const [status, setStatus] = useState<NoticePermissionStatus>(IDLE_STATUS);
  const alive = useRef(false);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);
  useEffect(() => {
    if (port === null) return;
    let reading = true;
    port
      .read()
      .then((state) => {
        if (reading && alive.current) setStatus({ state, failed: false, asking: false });
      })
      .catch((error: unknown) => {
        console.error('notice permission read failed:', error);
        if (reading && alive.current) setStatus((s) => ({ ...s, failed: true }));
      });
    return () => {
      reading = false;
    };
  }, [port]);
  return status;
}
