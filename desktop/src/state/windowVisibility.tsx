// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// One app-lifetime listener, above LockGate. Reveal awaits registration so its native
// snapshot cannot beat the listener. A refused or timed-out attempt leaves facts unknown.
import type { UnlistenFn } from '@tauri-apps/api/event';
import { type ReactNode, useEffect, useSyncExternalStore } from 'react';
import { onWindowVisibility } from '../ipc/events';
import type { WindowVisibility } from '../ipc/generated/WindowVisibility';
import { useVisibilityRegistered } from '../shell/reveal';

let current: WindowVisibility | null = null;
const listeners = new Set<() => void>();

function apply(next: WindowVisibility): void {
  if (current?.visible === next.visible && current.minimized === next.minimized) return;
  current = next;
  for (const listener of [...listeners]) listener();
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

const getSnapshot = () => current;

/** Only this registration may update facts or release reveal; late callbacks are inert. */
export function startWindowVisibility(ready = () => {}, timeoutMs = 2_000): () => void {
  let active = true;
  let settled = false;
  let unlisten: UnlistenFn | null = null;
  const settle = () => {
    if (!active || settled) return;
    settled = true;
    clearTimeout(timer);
    ready();
  };
  const refuse = (error: unknown) => {
    if (!active || settled) return;
    console.error('window-visibility subscription failed:', error);
    settle();
    active = false;
  };
  const timer = setTimeout(() => refuse(new Error('Listener registration timed out')), timeoutMs);
  onWindowVisibility((visibility) => {
    if (active) apply(visibility);
  })
    .then((off) => {
      if (!active) off();
      else {
        unlisten = off;
        settle();
      }
    })
    .catch(refuse);
  return () => {
    active = false;
    clearTimeout(timer);
    unlisten?.();
  };
}

/** Null means no native snapshot, and minimized:null is never converted to false. */
export function useWindowVisibility(): WindowVisibility | null {
  return useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
}

export function WindowVisibilityHost({ children }: { children: ReactNode }) {
  const ready = useVisibilityRegistered();
  useEffect(() => startWindowVisibility(ready), [ready]);
  return <>{children}</>;
}

export function resetWindowVisibility(): void {
  current = null;
  for (const listener of [...listeners]) listener();
}
