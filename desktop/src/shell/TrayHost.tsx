// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The tray's one app-lifetime owner (WI-898/952), mounted in the actual App inside QuitGate
// and outside LockGate: locking replaces the Shell, so the notice cannot live there, and a
// quit replaces everything, so this host — and with it the notice, its listener and every
// reply it was waiting for — goes when QuitGate wins.
//
// One `tray-changed` listener, installed before the first `tray_info` read: the read waits for
// the listener's registration (state/tray.ts), and every hint lands as one coalesced
// cancel-and-refetch, so a burst of hints is one read and a read can never answer stale. The
// ['tray'] query is this host's observer; Settings and any other consumer read the entry
// passively (state/tray.ts) and can never fetch, listen or poll. The listener is the host's
// registration, and StrictMode's transient cleanup drops only its own attempt: a registration
// whose installation finishes after its owner retired is disposed unlistened, and the replay's
// surviving registration is the one that releases the read.
//
// The notice presents the native shell's pending request — a native-minted `request_id` this
// page never invents or parses — for presentation and cancellation only. While a Continue
// reply waits, the native cache may briefly answer `closeNotice: null`: the submitted id is
// retained so the notice and its Cancel stay, without inventing eligibility; native remains
// the sole token authority, and neither a write's acknowledgement nor its refusal claims
// anything about hiding or rendering. Continue guards itself against a second submit; Cancel
// stays callable while Continue waits and freezes both only while its own reply runs (the old
// `busy` semantics). A reply is anchored to the owner registration and the presented request's
// identity: a superseded request retires it, a teardown retires it, and a stale settle —
// success, failure or error — touches nothing. On a failure the notice stays as it is with the
// refusal's safe words and a current-snapshot reconciliation; no rollback of any admitted
// write is claimed. The copy reads the gate's lock entry and the theme controller's settings
// entry (useNoticeFacts) — no second lock listener, no second settings read — and every fact
// must be in hand before the notice renders at all.
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { type ReactNode, useCallback, useEffect, useRef, useState } from 'react';
import { trayNoticeReply, uiErrorOf } from '../ipc/api';
import { onTrayChanged } from '../ipc/events';
import type { TrayCloseNotice as NativeRequest } from '../ipc/generated/TrayCloseNotice';
import type { UiError } from '../ipc/generated/UiError';
import { usePlatform } from '../state/platform';
import {
  readTrayInfoAfterListener,
  TRAY_KEY,
  trayListenerLanded,
  useNoticeFacts,
} from '../state/tray';
import { TrayCloseNotice } from './TrayCloseNotice';

/** The request this host presents, held by its native-minted id. */
interface Shown {
  readonly requestId: number;
}

export function TrayHost({ children }: { children: ReactNode }) {
  const client = useQueryClient();
  const { locked, settings } = useNoticeFacts();
  const { secrets } = usePlatform();

  // The owner's observer: the one fetch of ['tray'], waiting for the listener's registration.
  const query = useQuery({
    queryKey: TRAY_KEY,
    queryFn: () => readTrayInfoAfterListener(client),
    staleTime: Infinity,
  });

  // The owner registration: replaced by a remount (a StrictMode replay keeps the newer one),
  // retired by the real teardown. Replies and reads check it before and after they wait.
  const owner = useRef({ active: false });

  // The request presented, with the reply state of exactly this request; `shownRef` mirrors
  // `shown` for the callbacks, `identity` retires everything minted for an earlier request.
  const [shown, setShown] = useState<Shown | null>(null);
  const shownRef = useRef<Shown | null>(null);
  const identity = useRef(0);
  const [pendingContinue, setPendingContinue] = useState(false);
  const [pendingCancel, setPendingCancel] = useState(false);
  const [error, setError] = useState<UiError | null>(null);
  const pending = useRef({ continue: false, cancel: false });

  const adopt = useCallback((request: NativeRequest) => {
    identity.current += 1;
    shownRef.current = { requestId: request.requestId };
    setShown(shownRef.current);
    pending.current = { continue: false, cancel: false };
    setPendingContinue(false);
    setPendingCancel(false);
    setError(null);
  }, []);
  const dismiss = useCallback(() => {
    identity.current += 1;
    shownRef.current = null;
    setShown(null);
    pending.current = { continue: false, cancel: false };
    setPendingContinue(false);
    setPendingCancel(false);
    setError(null);
  }, []);

  // Reconcile with the native cache: adopt a request it holds, supersede one it replaced,
  // and drop one it no longer holds — except while an admitted Continue write waits, whose
  // submitted id is retained for presentation and Cancel however the cache reads meanwhile.
  useEffect(() => {
    const native = query.data?.closeNotice ?? null;
    const current = shownRef.current;
    if (current === null) {
      if (native !== null) adopt(native);
      return;
    }
    if (native !== null && native.requestId !== current.requestId) {
      adopt(native);
      return;
    }
    if (native === null && !pending.current.continue) dismiss();
  }, [query.data, adopt, dismiss]);

  // The one listener. A hint is one coalesced reread: cancel the read in flight (a reverted
  // answer cannot land), then read again — a hint during a read schedules another, so the
  // last answer reflects the last hint. The registration that stays releases the first read;
  // one whose owner retired is disposed; a refused registration still releases the read, for
  // the read must not wait for ever on an event the page cannot hear (state/lock.ts's rule).
  useEffect(() => {
    const mine = { active: false };
    owner.current = mine;
    mine.active = true;
    let off: (() => void) | undefined;
    let scheduled = false;
    const alive = () => mine.active && owner.current === mine;
    const reread = () => {
      if (scheduled || !alive()) return;
      scheduled = true;
      setTimeout(() => {
        scheduled = false;
        if (!alive()) return;
        void client
          .cancelQueries({ queryKey: TRAY_KEY, exact: true }, { revert: true })
          .then(() => {
            if (alive()) return client.refetchQueries({ queryKey: TRAY_KEY, exact: true });
            return undefined;
          })
          .catch(() => {});
      }, 0);
    };
    onTrayChanged(reread)
      .then((unlisten) => {
        if (!alive()) {
          unlisten();
          return;
        }
        off = unlisten;
        trayListenerLanded(client);
      })
      .catch((reason: unknown) => {
        console.error('tray-changed is not heard:', reason);
        if (alive()) trayListenerLanded(client);
      });
    return () => {
      mine.active = false;
      off?.();
      void client.cancelQueries({ queryKey: TRAY_KEY, exact: true }).catch(() => {});
    };
  }, [client]);

  const onContinue = () => {
    const current = shownRef.current;
    if (current === null || pending.current.continue || pending.current.cancel) return;
    const mine = owner.current;
    const stamp = identity.current;
    pending.current.continue = true;
    setPendingContinue(true);
    setError(null);
    trayNoticeReply(current.requestId, 'continue')
      .then(() => {
        // The acknowledged write settled; the notice's request is answered. Nothing here
        // claims the window hid: what the native does with the close is the native's.
        if (!mine.active || identity.current !== stamp) return;
        dismiss();
      })
      .catch((reason: unknown) => {
        if (!mine.active || identity.current !== stamp) return;
        pending.current.continue = false;
        setPendingContinue(false);
        setError(uiErrorOf(reason));
        // Reconcile with the current snapshot: superseded or gone shows in the next read.
        void client
          .cancelQueries({ queryKey: TRAY_KEY, exact: true }, { revert: true })
          .then(() => client.refetchQueries({ queryKey: TRAY_KEY, exact: true }))
          .catch(() => {});
      });
  };

  const onCancel = () => {
    const current = shownRef.current;
    if (current === null || pending.current.cancel) return;
    const mine = owner.current;
    const stamp = identity.current;
    pending.current.cancel = true;
    setPendingCancel(true);
    trayNoticeReply(current.requestId, 'cancel')
      .then(() => {
        // The request was taken back. No rollback of any write already admitted is claimed.
        if (!mine.active || identity.current !== stamp) return;
        dismiss();
      })
      .catch((reason: unknown) => {
        if (!mine.active || identity.current !== stamp) return;
        pending.current.cancel = false;
        setPendingCancel(false);
        setError(uiErrorOf(reason));
        void client
          .cancelQueries({ queryKey: TRAY_KEY, exact: true }, { revert: true })
          .then(() => client.refetchQueries({ queryKey: TRAY_KEY, exact: true }))
          .catch(() => {});
      });
  };

  return (
    <>
      {children}
      {/* The whole truth must be in hand: without the lock or the settings the copy would
          guess, and the notice never guesses. */}
      {shown !== null && locked !== undefined && settings !== undefined && (
        <TrayCloseNotice
          settings={settings}
          mode={secrets.mode}
          locked={locked}
          busy={pendingCancel}
          pendingContinue={pendingContinue}
          error={error}
          onContinue={onContinue}
          onCancel={onCancel}
        />
      )}
    </>
  );
}
