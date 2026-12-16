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
//
// The readiness handshake (WI-953, corrected by findings v3): the native shell mints ONE
// current registration per eligibility edge, and the episode is owned by ONE effect with
// per-attempt closure state. Eligibility is the whole truth in hand: this owner's listener
// landed, the owner read is ACTUALLY usable (`query.data` present AND no settled error — a
// pending refresh keeps the last good data and retains the episode, while a settled failure
// revokes it and recovery requires a successful fresh read) and the canonical lock/settings
// entries are settled successes. Every continuation is anchored to its exact registration:
// a stale completion can neither clear, ready nor quit a successor; a late completion
// revokes only its own never-installed id; a refused ready stays retired until the next
// real eligibility edge or a new owner — never a retry loop. A failed retirement of the
// CURRENT registration asks the EXISTING normal app quit once; a successor already
// established is never quit for a stale episode. Honest limits: no IPC-based protocol can
// prove delivery when the whole bridge is unreachable — page-start and the native quit
// remain the authoritative native fences, and a stale or foreign id is refused or a no-op
// by the native, so it can never harm a successor.
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { type ReactNode, type RefObject, useCallback, useEffect, useRef, useState } from 'react';
import {
  quit,
  trayNoticePrepare,
  trayNoticeReady,
  trayNoticeReply,
  trayNoticeRevoke,
  uiErrorOf,
} from '../ipc/api';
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
  const { locked, settings, factsUsable } = useNoticeFacts();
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

  // WI-953: the readiness handshake's reactive facts — whether THIS owner's own listener
  // registration landed, and the owner generation (bumped by every listener teardown, so a
  // replay or remount obtains a genuinely new owner, whose episode is a keyed remount).
  // State, never a bare ref: a change must re-run the episode.
  const [listenerUp, setListenerUp] = useState(false);
  const [ownerGen, setOwnerGen] = useState(0);
  const quitRunRef = useRef(false);

  /** The page's one conservative fallback for a retirement it cannot prove (WI-953): the
   * EXISTING normal app quit, once per failed retirement episode. No IPC-based protocol can
   * prove delivery when the whole bridge is unreachable — page-start and the native quit
   * remain the authoritative native fences; this asks, it never claims. */
  const fallbackQuit = useCallback(() => {
    if (quitRunRef.current) return;
    quitRunRef.current = true;
    void quit().catch(() => {});
  }, []);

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
  // WI-953: readiness tracks the SUCCESSFUL registration separately — `listenerUp` rises
  // only for a registration that landed and stayed, so a refusal releases the read exactly
  // as WI-952 did while never claiming the readiness that a refusal did not earn.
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
        setListenerUp(true);
      })
      .catch((reason: unknown) => {
        console.error('tray-changed is not heard:', reason);
        if (alive()) trayListenerLanded(client);
      });
    return () => {
      mine.active = false;
      setListenerUp(false);
      off?.();
      // WI-953: the listener teardown ends THIS owner's generation — the episode
      // effect's own cleanup disposes its current registration (its failure asks
      // the normal quit once), and the bump makes a replayed or remounted owner
      // acquire a genuinely NEW registration, never the revoked old id.
      setOwnerGen((generation) => generation + 1);
      void client.cancelQueries({ queryKey: TRAY_KEY, exact: true }).catch(() => {});
    };
  }, [client]);

  // The readiness episode (WI-953, corrected by findings v3): owned by the keyed child
  // below — one attempt per REAL eligibility edge per owner generation, with per-attempt
  // closure state, so no shared latch a stale continuation could mutate even exists.
  const readUsable = query.data !== undefined && !query.isError;
  const ability = listenerUp && readUsable && factsUsable;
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
      {/* The readiness episode: keyed by the owner generation, so a replayed or
          remounted owner obtains a genuinely NEW registration, never the revoked
          old id (WI-953). */}
      <ReadinessEpisode
        key={ownerGen}
        ability={ability}
        owner={owner}
        fallbackQuit={fallbackQuit}
      />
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

/** One readiness episode (WI-953, corrected by findings v3): keyed by the owner
 * generation, so the component's own mount IS the real eligibility edge of a new owner,
 * and `ability` crossing into usable is the edge of a recovered one — one attempt per
 * edge, with per-attempt closure state and no shared latch a stale continuation could
 * mutate. Usable means an ACTUALLY usable owner read (`query.data` present AND no
 * settled error — a pending refresh keeps the last good data and retains the episode; a
 * settled failure disposes it, and recovery requires a successful fresh read) plus the
 * canonical lock/settings entries settled successful (the parent's `factsUsable`).
 *
 * Every continuation is anchored to its exact registration id: a stale completion can
 * neither clear, ready nor quit a successor; a late completion revokes only its own
 * never-installed id (the native one-current lifecycle fences the orphan); a refused
 * ready leaves the episode retired until the component is re-keyed or ability genuinely
 * recovers — never a retry loop. A failed retirement of the CURRENT registration asks
 * the existing normal app quit ONCE; a successor already established is never quit for
 * a stale episode. The platform assumption, precisely: a dead page cannot produce fresh
 * callbacks, and same-webview invokes arrive in order — a violation degrades to a
 * refused ready and a retired episode, fail-closed, never a wrong ready. */
function ReadinessEpisode({
  ability,
  owner,
  fallbackQuit,
}: {
  ability: boolean;
  owner: RefObject<{ active: boolean }>;
  fallbackQuit: () => void;
}) {
  const registrationRef = useRef<number | null>(null);
  useEffect(() => {
    const mine = owner.current;
    const alive = () => mine.active && owner.current === mine;
    let superseded = false;
    let current: number | null = null;

    // Retires the CURRENT registration of THIS attempt: its own id is revoked; if that
    // revoke itself rejects while nothing newer was installed, the one-off normal quit
    // is asked for this failed retirement (never for an already-replaced episode).
    const dispose = () => {
      if (current === null) return;
      const id = current;
      current = null;
      registrationRef.current = null;
      void trayNoticeRevoke(id).catch(() => {
        if (registrationRef.current === null) fallbackQuit();
      });
    };

    if (ability) {
      trayNoticePrepare()
        .then((id) => {
          // A late completion after this attempt was superseded (or the owner
          // retired): revoke ONLY this never-installed minted id — no quit,
          // no shared-latch mutation, and the native one-current lifecycle
          // fences the orphan.
          if (superseded || !alive()) {
            void trayNoticeRevoke(id).catch(() => {});
            return;
          }
          current = id;
          registrationRef.current = id;
          return trayNoticeReady(id).catch(() => {
            // The announcement was refused: this episode stays retired (its own
            // id disposed) until the next real eligibility edge or a new owner —
            // never a retry, and a newer registration is untouched by this stale
            // rejection.
            if (superseded || !alive() || current !== id) return;
            dispose();
          });
        })
        .catch(() => {
          // A prepare refusal (a terminal leaf, a checked counter's exhaustion) is
          // permanent for this process: this owner keeps no readiness episode.
          // No retry loop, nothing to revoke — nothing was minted.
        });
    }

    return () => {
      // The attempt ends on every real transition (an ability edge, a new owner, the
      // teardown): the CURRENT registration is disposed — its revocation failure is a
      // failed retirement of the live episode and asks the normal quit once.
      superseded = true;
      dispose();
    };
  }, [ability, fallbackQuit, owner]);
  return null;
}
