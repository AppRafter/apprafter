// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Shared live-read chrome and shell facts helper for all four Data screen tabs (D.8).
import { type UseQueryResult, useQueryClient } from '@tanstack/react-query';
import {
  type ReactNode,
  useCallback,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
} from 'react';
import { Button } from '../../components/Button';
import { SpinnerGapIcon } from '../../components/icons';
import { PageHeader } from '../../components/PageHeader';
import { StatePanel } from '../../components/StatePanel';
import { StatusPill } from '../../components/StatusPill';
import { Switch } from '../../components/Switch';
import type { LiveRead } from '../../ipc/generated/LiveRead';
import type { NotifierInfo } from '../../ipc/generated/NotifierInfo';
import type { Refresh } from '../../ipc/generated/Refresh';
import type { UiError } from '../../ipc/generated/UiError';
import type { WindowVisibility } from '../../ipc/generated/WindowVisibility';
import type { Scope } from '../../ipc/lifecycle';
import { relativeAge } from '../../state/ages';
import { NOTIFIER_INFO_KEY } from '../../state/inbox';
import { isLivePolling } from '../../state/live';
import { useSettings } from '../../state/settings';
import { useTabActive } from '../../state/tab';
import { useWindowVisibility } from '../../state/windowVisibility';
import { type AccessActions, AccessState, ReadErrorState } from '../access/AccessState';
import { useTargetFlows } from '../flows';
import type { ReadTabPreviewOwner } from '../readTab/ReadTabPreview';

const NOT_KNOWN: WindowVisibility = { visible: false, minimized: null };

export interface DataSectionFacts {
  readonly owner: ReadTabPreviewOwner;
  readonly target: string;
  readonly live: boolean;
  readonly onLiveChange: (live: boolean) => void;
  readonly blocked: boolean;
  readonly closed: boolean;
  readonly visibility: WindowVisibility;
  readonly refresh: Refresh;
  readonly pauseHidden: boolean;
  readonly now: number;
  readonly lastContact: number | null;
  readonly guardedRefresh: (refetch: () => Promise<unknown>) => void;
  readonly runCommand: (action: () => void) => void;
  readonly flows: ReturnType<typeof useTargetFlows>;
  readonly onOpenTarget: () => void;
  readonly onSecurity: () => void;
}

export function useDataSectionFacts({
  owner,
  live,
  onLiveChange,
  onOpenTarget,
  onSecurity,
  blocked,
}: {
  readonly owner: ReadTabPreviewOwner;
  readonly live: boolean;
  readonly onLiveChange: (live: boolean) => void;
  readonly onOpenTarget: () => void;
  readonly onSecurity: () => void;
  readonly blocked: boolean;
}): DataSectionFacts {
  const closed = useSyncExternalStore(
    useCallback((onStoreChange: () => void) => owner.scope.onGone(onStoreChange), [owner.scope]),
    () => owner.scope.gone(),
  );
  const visibility = useWindowVisibility() ?? NOT_KNOWN;
  const settings = useSettings();
  const refresh = settings.data?.refresh ?? '5';
  const pauseHidden = settings.data?.pauseHidden ?? true;
  const flows = useTargetFlows();
  const client = useQueryClient();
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
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 30_000);
    return () => clearInterval(timer);
  }, []);
  const active = useTabActive();
  const gate: WindowVisibility = useMemo(
    () => (blocked ? NOT_KNOWN : visibility),
    [blocked, visibility],
  );

  const gateRef = useRef({
    closed,
    blocked,
    scope: owner.scope,
    visibility: gate,
    pauseHidden,
  });
  useEffect(() => {
    gateRef.current = {
      closed,
      blocked,
      scope: owner.scope,
      visibility: gate,
      pauseHidden,
    };
  });

  const guardedRefresh = useCallback((refetch: () => Promise<unknown>): void => {
    const f = gateRef.current;
    if (
      f.closed ||
      f.blocked ||
      f.scope.gone() ||
      !isLivePolling({
        tabActive: true,
        live: true,
        visibility: f.visibility,
        pauseHidden: f.pauseHidden,
      })
    ) {
      return;
    }
    void refetch().catch(() => undefined);
  }, []);

  const commands = useRef<{ owner: ReadTabPreviewOwner; active: boolean } | null>(null);
  useEffect(() => {
    commands.current = { owner, active: active && !blocked && !closed };
    return () => {
      commands.current = null;
    };
  });

  const runCommand = useCallback(
    (action: () => void): void => {
      if (owner.scope.gone()) return;
      if (commands.current?.owner !== owner || !commands.current.active) return;
      action();
    },
    [owner],
  );

  return useMemo(
    () => ({
      owner,
      target: owner.target,
      live,
      onLiveChange,
      blocked,
      closed,
      visibility: gate,
      refresh,
      pauseHidden,
      now,
      lastContact,
      guardedRefresh,
      runCommand,
      flows,
      onOpenTarget,
      onSecurity,
    }),
    [
      owner,
      live,
      onLiveChange,
      blocked,
      closed,
      gate,
      refresh,
      pauseHidden,
      now,
      lastContact,
      guardedRefresh,
      runCommand,
      flows,
      onOpenTarget,
      onSecurity,
    ],
  );
}

export type DataReadView<T> =
  | { readonly status: 'pending' }
  | { readonly status: 'error'; readonly error: UiError }
  | { readonly status: 'ready'; readonly value: LiveRead<T> };

export function dataReadView<T>(
  query: UseQueryResult<LiveRead<T>>,
  owner: ReadTabPreviewOwner,
): DataReadView<T> {
  if (query.isError) return { status: 'error', error: owner.errorOf(query.error) };
  if (query.data !== undefined) return { status: 'ready', value: query.data };
  return { status: 'pending' };
}

export function useDataReadChrome<T>(
  query: UseQueryResult<LiveRead<T>>,
  facts: DataSectionFacts,
  primaryAction?: ReactNode,
): {
  readonly controls: ReactNode;
  readonly actions: AccessActions;
  readonly polling: boolean;
  readonly fetching: boolean;
  readonly lastReadAt: number | null;
  readonly refreshOpen: boolean;
} {
  const active = useTabActive();
  const scope = facts.owner.scope;
  const reachedAt =
    query.isError || query.data === undefined || query.data.reach.status !== 'reached'
      ? null
      : query.data.at;
  const lastReachedRef = useRef<{ scope: Scope; target: string; at: number | null } | null>(null);
  useEffect(() => {
    if (reachedAt === null) return;
    const previous = lastReachedRef.current;
    const record =
      previous !== null && previous.scope === scope && previous.target === facts.target
        ? previous
        : { scope, target: facts.target, at: null };
    record.at = reachedAt;
    lastReachedRef.current = record;
  }, [reachedAt, scope, facts.target]);
  const retained = lastReachedRef.current;
  const lastReadAt =
    reachedAt ??
    (retained !== null && retained.scope === scope && retained.target === facts.target
      ? retained.at
      : null);

  const liveSwitchId = useId();
  const windowHold = !isLivePolling({
    tabActive: true,
    live: true,
    visibility: facts.visibility,
    pauseHidden: facts.pauseHidden,
  });
  const polling =
    !facts.closed &&
    isLivePolling({
      tabActive: active,
      live: facts.live,
      visibility: facts.visibility,
      pauseHidden: facts.pauseHidden,
    });
  const fetching = query.isFetching;
  const readState = (() => {
    if (query.isPending && fetching) return 'Reading…';
    if (lastReadAt === null) {
      if (query.isPending && !polling && !facts.closed && !facts.blocked) {
        return 'Not read yet — press Refresh';
      }
      return polling ? 'Polling' : 'Last read unavailable';
    }
    return polling
      ? `Polling · last read ${relativeAge(lastReadAt, facts.now)}`
      : `Last read ${relativeAge(lastReadAt, facts.now)}`;
  })();
  const refreshOpen = !facts.closed && !facts.blocked && !windowHold;

  const controls = (
    <div className="read-tab-preview-controls">
      <Switch
        id={liveSwitchId}
        checked={facts.live}
        onChange={facts.onLiveChange}
        label={facts.live ? 'Live' : 'Paused'}
      />
      <label htmlFor={liveSwitchId}>{facts.live ? 'Live' : 'Paused'}</label>
      {facts.live && windowHold && (
        <StatusPill tone="warn" dot>
          Paused
        </StatusPill>
      )}
      <span className="read-tab-preview-polling">{readState}</span>
      <Button onClick={() => facts.guardedRefresh(() => query.refetch())} disabled={!refreshOpen}>
        Refresh
      </Button>
      {primaryAction}
    </div>
  );

  const actions: AccessActions = {
    retry: () => facts.guardedRefresh(() => query.refetch()),
    doctor: () => facts.runCommand(() => facts.flows.doctor(facts.target)),
    openTarget: () => facts.runCommand(facts.onOpenTarget),
    toolchain: () => facts.runCommand(() => facts.flows.toolchain()),
    security: () => facts.runCommand(facts.onSecurity),
  };

  return { controls, actions, polling, fetching, lastReadAt, refreshOpen };
}

export function DataPageFrame({
  target,
  controls,
  tabs,
  children,
}: {
  readonly target: string;
  readonly controls: ReactNode;
  readonly tabs: ReactNode;
  readonly children: ReactNode;
}): ReactNode {
  return (
    <div className="page data-page">
      <PageHeader
        title="Data"
        size={22}
        sub={`Shared databases, volumes, sealed secrets and source credentials on ${target}.`}
        actions={controls}
      />
      {tabs}
      {children}
    </div>
  );
}

export function DataNamespaceScopeBar({
  namespace,
  onChangeNamespace,
}: {
  readonly namespace: string | null;
  readonly onChangeNamespace: (ns: string | null) => void;
}): ReactNode {
  const [draft, setDraft] = useState(namespace ?? '');
  const inputId = useId();
  const apply = () => {
    const trimmed = draft.trim();
    onChangeNamespace(trimmed === '' ? null : trimmed);
  };
  return (
    <form
      className="data-toolbar"
      onSubmit={(e) => {
        e.preventDefault();
        apply();
      }}
    >
      <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
        <label htmlFor={inputId} className="read-tab-preview-polling">
          Server namespace scope (--namespace)
        </label>
        <input
          id={inputId}
          type="text"
          className="data-search-input"
          style={{ width: 180, paddingLeft: 10 }}
          placeholder="All namespaces"
          aria-label="Scope read to namespace"
          value={draft}
          onChange={(e) => setDraft(e.target.value)}
        />
        <Button size={26} type="submit">
          Apply
        </Button>
        {namespace !== null && (
          <Button
            size={26}
            variant="ghost"
            onClick={() => {
              setDraft('');
              onChangeNamespace(null);
            }}
          >
            All namespaces
          </Button>
        )}
      </div>
    </form>
  );
}

export function DataReadGate<T>({
  read,
  target,
  lastContact,
  now,
  actions,
  loadingTitle,
  children,
}: {
  readonly read: DataReadView<T>;
  readonly target: string;
  readonly lastContact: number | null;
  readonly now: number;
  readonly actions: AccessActions;
  readonly loadingTitle: string;
  readonly children: (report: T) => ReactNode;
}): ReactNode {
  if (read.status === 'pending') {
    return (
      <StatePanel
        tone="neutral"
        icon={SpinnerGapIcon}
        title={loadingTitle}
        text={`Fetching the current state from ${target}.`}
      />
    );
  }
  if (read.status === 'error') {
    return (
      <ReadErrorState
        target={target}
        error={read.error}
        lastContact={lastContact}
        now={now}
        actions={actions}
      />
    );
  }
  if (read.value.reach.status !== 'reached' || read.value.report === null) {
    return (
      <AccessState
        reach={read.value.reach}
        target={target}
        lastContact={lastContact}
        now={now}
        actions={actions}
      />
    );
  }
  return children(read.value.report);
}
