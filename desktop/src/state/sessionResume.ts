// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Non-secret tab resume across automatic locks (idle / os_session): remembers only which
// cluster tabs were open (and which one was active, never Inbox or Security and never any
// cluster data or query state) in LockGate memory so Shell starts a fresh session scope after
// unlock without losing open tabs. Explicit manual lock, startup, and secrets_locked clear it.
import { createContext, useContext, useMemo, useRef } from 'react';
import type { Session, TargetTab } from './session';

export interface SavedTabSession {
  readonly tabs: readonly TargetTab[];
  readonly activeTabKey: string | null;
}

export interface SessionResumeHandle {
  readonly peek: () => SavedTabSession | null;
  readonly remember: (session: Session) => void;
  readonly clear: () => void;
}

/** In-memory tab resume holder owned by LockGate across Shell unmounts. */
export function useSessionResume(): SessionResumeHandle {
  const saved = useRef<SavedTabSession | null>(null);
  return useMemo(
    () => ({
      peek: () => saved.current,
      remember: (session) => {
        saved.current =
          session.tabs.length === 0
            ? null
            : {
                tabs: session.tabs,
                activeTabKey: session.view.kind === 'tab' ? session.view.key : null,
              };
      },
      clear: () => {
        saved.current = null;
      },
    }),
    [],
  );
}

/** Provided by LockGate; null when a test renders Shell directly without a gate. */
export const SessionResumeContext = createContext<SessionResumeHandle | null>(null);

export function useSessionResumeHandle(): SessionResumeHandle | null {
  return useContext(SessionResumeContext);
}
