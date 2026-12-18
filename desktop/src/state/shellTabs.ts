// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Event-owned tab lifetimes. The pure reducer decides the next session first; only its
// actual tabs allocate owners. Nothing in a render, updater or effect allocates a scope.
import * as api from '../ipc/api';
import type { ReadId } from '../ipc/generated/ReadId';
import { newScope, type Scope, type ScopeHandle } from '../ipc/lifecycle';
import {
  createReadTabPreviewOwner,
  type ReadTabPreviewOwner,
} from '../screens/readTab/ReadTabPreview';
import { INITIAL_SESSION, type Session, type SessionAction, sessionReducer } from './session';

let nextReadId: ReadId = 1;

export function nextAppReadId(): ReadId {
  return nextReadId++;
}

/** Test reset only; production never reuses an id. */
export function resetAppReadIds(next: ReadId = 1): void {
  nextReadId = next;
}

interface Entry {
  readonly handle: ScopeHandle;
  readonly owner: ReadTabPreviewOwner;
}

export interface ShellTabOwners {
  /** A lookup only: a missing owner never allocates anything. */
  readonly ownerOf: (key: string) => ReadTabPreviewOwner | null;
  /** Run from a navigation event. Null means this ORIGINAL session has ended. */
  readonly dispatch: (action: SessionAction) => Session | null;
}

/** A plain, initially empty container; creation registers nothing with its parent. */
export function createShellTabOwners(scope: Scope): ShellTabOwners {
  const entries = new Map<string, Entry>();
  let current = INITIAL_SESSION;
  return {
    ownerOf: (key) => entries.get(key)?.owner ?? null,
    dispatch: (action) => {
      if (scope.gone()) return null;
      const next = sessionReducer(current, action);
      for (const [key, entry] of entries) {
        const tab = next.tabs.find((tab) => tab.key === key);
        if (tab?.target !== entry.owner.target) {
          entry.handle.end();
          entries.delete(key);
        }
      }
      for (const tab of next.tabs) {
        if (entries.has(tab.key)) continue;
        const handle = newScope(scope);
        const owner = createReadTabPreviewOwner({
          scope: handle.scope,
          target: tab.target,
          api,
          nextReadId: nextAppReadId,
          errorOf: api.uiErrorOf,
          onCancelError: (error) => console.error('read_cancel failed:', error),
          onCleanupError: (error) => console.error('node inspection cleanup failed:', error),
          receiptNow: () => Date.now(),
        });
        entries.set(tab.key, { handle, owner });
      }
      // Advance synchronously, including two actions before React next renders (Inbox opens).
      current = next;
      return next;
    },
  };
}
