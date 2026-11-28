// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Applications section's host (WI-1054): the one component ShellTab mounts for the apps
// section, joining the pure AppsScreen to the read foundation exactly as ReadTabView joins
// the D.5 frame — the tab-level owner's OWN scope, the window's ONE app-unique ReadId
// allocator (`owner.nextReadId`) and the existing `read_cancel` path, the real `api.appList`
// on the wire, and the saved settings and native visibility facts the D.5 view uses. No
// second id pool, no hidden fetch, no second frame: one `useAppsListRead` per (target,
// 'apps'), keyed ['live', target, 'apps'], whose hiding (the section change, the tab hide)
// and whose scope's end cancel exactly that key through the foundation's own effect.
//
// The header controls are the read screens' own: one Live/Paused switch (the session's
// per-tab switch, through the Shell's dispatch), the paused word where the window holds the
// loop, the state line in the frame's words, and a manual Refresh whose gate is the polling
// gate plus the owner's lifetime, honestly disabled when any of it is closed. The access
// panels' actions are the Shell's own handlers — retry is this read's guarded refresh —
// and a blocked interaction or an ended owner leaves every command inert.

import { useQueryClient } from '@tanstack/react-query';
import {
  type ReactNode,
  useCallback,
  useEffect,
  useId,
  useRef,
  useState,
  useSyncExternalStore,
} from 'react';
import { Button } from '../../components/Button';
import { StatusPill } from '../../components/StatusPill';
import { Switch } from '../../components/Switch';
import { appList as appListWire } from '../../ipc/api';
import type { NotifierInfo } from '../../ipc/generated/NotifierInfo';
import type { Refresh } from '../../ipc/generated/Refresh';
import type { WindowVisibility } from '../../ipc/generated/WindowVisibility';
import type { Scope } from '../../ipc/lifecycle';
import { relativeAge } from '../../state/ages';
import { useAppsListRead } from '../../state/apps';
import { NOTIFIER_INFO_KEY } from '../../state/inbox';
import { isLivePolling } from '../../state/live';
import { useSettings } from '../../state/settings';
import { useTabActive } from '../../state/tab';
import { useWindowVisibility } from '../../state/windowVisibility';
import type { AccessActions } from '../access/AccessState';
import { useTargetFlows } from '../flows';
import type { ReadTabPreviewOwner } from '../readTab/ReadTabPreview';
import { AppsScreen } from './AppsScreen';

/** What the gates answer while the OS has said nothing: closed, and never a claimed fact. */
const NOT_KNOWN: WindowVisibility = { visible: false, minimized: null };

export interface AppsScreenHostProps {
  /** This tab's read owner: the scope, the target, the id allocator and the cancel path. */
  readonly owner: ReadTabPreviewOwner;
  /** The tab's Live switch, held by the session (absent is on); controlled, as the D.5 view's. */
  readonly live: boolean;
  readonly onLiveChange: (live: boolean) => void;
  /** "Open the target": the tab's own Target section, through the Shell's dispatch. */
  readonly onOpenTarget: () => void;
  /** The store-refused panel's Security route (the Shell's showSecurity). */
  readonly onSecurity: () => void;
  /** The app's overlay makes retained manual actions inert as well as the visible controls. */
  readonly blocked: boolean;
}

/** True from the moment the scope has ended, re-rendering when it does (and if it did). */
function useScopeGone(scope: Scope): boolean {
  const subscribe = useCallback(
    (onStoreChange: () => void) => scope.onGone(onStoreChange),
    [scope],
  );
  return useSyncExternalStore(subscribe, () => scope.gone());
}

export function AppsScreenHost({
  owner,
  live,
  onLiveChange,
  onOpenTarget,
  onSecurity,
  blocked,
}: AppsScreenHostProps): ReactNode {
  const flows = useTargetFlows();
  const client = useQueryClient();
  const active = useTabActive();
  const visibility = useWindowVisibility();
  const settings = useSettings().data;
  const refresh = (settings?.refresh ?? '5') as Refresh;
  const pauseHidden = settings?.pauseHidden ?? true;
  const scope = owner.scope;
  const closed = useScopeGone(scope);
  const gate = visibility ?? NOT_KNOWN;

  // The native pulse's last contact for this target: a read of the Shell's shared notifier
  // query cache (its own key, its own fetch), never a second fetch and never faked to now.
  const subscribe = useCallback(
    (changed: () => void) => client.getQueryCache().subscribe(changed),
    [client],
  );
  const snapshot = useCallback(
    () => client.getQueryData<NotifierInfo>(NOTIFIER_INFO_KEY) ?? null,
    [client],
  );
  const notifier = useSyncExternalStore(subscribe, snapshot);
  const pulse = notifier?.targets.find((entry) => entry.target === owner.target);
  const lastContact = pulse?.lastContact ?? null;

  // The display clock: ages tick without any read, query or event behind them.
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 30_000);
    return () => clearInterval(timer);
  }, []);

  // The one apps read of this (target, kind): the owner's allocator and cancel path, the
  // real wire. The foundation owns the gates and the cancellation.
  const query = useAppsListRead({
    target: owner.target,
    appList: appListWire,
    nextReadId: owner.nextReadId,
    readCancel: owner.readApi.readCancel,
    onCancelError: owner.onCancelError,
    refresh,
    live,
    visibility: gate,
    pauseHidden,
  });

  // The header's freshness fact (the frame's WI-963 line): this page's reached read's own
  // `at`, retained across a later failure, per owner and target, never across either.
  const reachedAt =
    query.isError || query.data === undefined || query.data.reach.status !== 'reached'
      ? null
      : query.data.at;
  const lastReachedRef = useRef<{ scope: Scope; target: string; at: number | null } | null>(null);
  useEffect(() => {
    if (reachedAt === null) return;
    const previous = lastReachedRef.current;
    const record =
      previous !== null && previous.scope === scope && previous.target === owner.target
        ? previous
        : { scope, target: owner.target, at: null };
    record.at = reachedAt;
    lastReachedRef.current = record;
  }, [reachedAt, scope, owner.target]);
  const retained = lastReachedRef.current;
  const lastReadAt =
    reachedAt ??
    (retained !== null && retained.scope === scope && retained.target === owner.target
      ? retained.at
      : null);

  // The manual refresh reads the latest committed facts, never its render's snapshot: the
  // owner stops at its unmount and at its scope's end, whoever still holds the handler.
  const aliveRef = useRef(true);
  useEffect(() => {
    aliveRef.current = true;
    return () => {
      aliveRef.current = false;
    };
  }, []);
  useEffect(() => scope.onGone(() => (aliveRef.current = false)), [scope]);
  const factsRef = useRef<{
    active: boolean;
    visibility: WindowVisibility;
    pauseHidden: boolean;
    blocked: boolean;
    closed: boolean;
    refetch: () => Promise<unknown>;
  } | null>(null);
  useEffect(() => {
    factsRef.current = {
      active,
      visibility: gate,
      pauseHidden,
      blocked,
      closed: closed || scope.gone(),
      refetch: () => query.refetch(),
    };
  });
  const refreshNow = useCallback(() => {
    const facts = factsRef.current;
    if (facts === null) return;
    if (!aliveRef.current || facts.closed || facts.blocked) return;
    // `refetch` bypasses the query's enabled, so the gate is checked here, latest, with the
    // live switch forced on: a manual refresh works with the switch off, and still honours
    // the tab, the window and the saved minimized pause.
    if (
      !isLivePolling({
        tabActive: facts.active,
        live: true,
        visibility: facts.visibility,
        pauseHidden: facts.pauseHidden,
      })
    ) {
      return;
    }
    void facts.refetch().catch(() => undefined);
  }, []);

  // The commands' latest facts: an overlay (blocked) or a hidden tab leaves them inert, and
  // a handler kept from an earlier render never starts an ended owner's work.
  const commands = useRef<{ owner: ReadTabPreviewOwner; active: boolean } | null>(null);
  useEffect(() => {
    commands.current = { owner, active: active && !blocked && !closed };
    return () => {
      commands.current = null;
    };
  });
  const run = (action: () => void) => {
    if (owner.scope.gone()) return;
    if (commands.current?.owner !== owner || !commands.current.active) return;
    action();
  };

  // The access panels' actions, the Shell's own handlers; retry is this read's refresh.
  const actions: AccessActions = {
    retry: refreshNow,
    doctor: () => run(() => flows.doctor(owner.target)),
    openTarget: () => run(onOpenTarget),
    toolchain: () => run(() => flows.toolchain()),
    security: () => run(onSecurity),
  };

  // The header controls, the read screens' own set (the frame's WI-963 shapes): the
  // session's Live switch, the window's own paused word, the state line, and the manual
  // Refresh, disabled honestly when any gate is closed.
  const liveSwitchId = useId();
  const polling =
    !closed && isLivePolling({ tabActive: active, live, visibility: gate, pauseHidden });
  // B81: the window's own pause, independent of the switch — with Live ON but the window
  // hidden (or not yet reported), the loop is paused and the header says so beside the switch.
  const windowHold = !isLivePolling({ tabActive: true, live: true, visibility: gate, pauseHidden });
  const fetching = query.isFetching;
  const readState = (() => {
    if (query.isPending && fetching) return 'Reading…';
    if (lastReadAt === null) {
      if (query.isPending && !polling && !closed && !blocked) return 'Not read yet — press Refresh';
      return polling ? 'Polling' : 'Last read unavailable';
    }
    return polling
      ? `Polling · last read ${relativeAge(lastReadAt, now)}`
      : `Last read ${relativeAge(lastReadAt, now)}`;
  })();
  const refreshOpen = !closed && !blocked && !windowHold;
  const controls = (
    <div className="read-tab-preview-controls">
      <Switch
        id={liveSwitchId}
        checked={live}
        onChange={onLiveChange}
        label={live ? 'Live' : 'Paused'}
      />
      <label htmlFor={liveSwitchId}>{live ? 'Live' : 'Paused'}</label>
      {live && windowHold && (
        <StatusPill tone="warn" dot>
          Paused
        </StatusPill>
      )}
      <span className="read-tab-preview-polling">{readState}</span>
      <Button onClick={refreshNow} disabled={!refreshOpen}>
        Refresh
      </Button>
    </div>
  );

  return (
    <AppsScreen
      target={owner.target}
      lastContact={lastContact}
      now={now}
      actions={actions}
      read={
        query.isError
          ? { status: 'error', error: owner.errorOf(query.error) }
          : query.data !== undefined
            ? { status: 'ready', value: query.data }
            : { status: 'pending' }
      }
      fetching={fetching}
      polling={polling}
      lastReadAt={lastReadAt}
      refreshOpen={refreshOpen}
      liveControl={controls}
    />
  );
}
