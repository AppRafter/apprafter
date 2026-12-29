// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Approvals section's host (D.7, WI-1180): the one component ShellTab mounts for the
// approvals section, joining the pure screens to the read foundation exactly as the
// Applications host joins its own — the tab-level owner's OWN scope, the window's ONE
// read-id allocator (`owner.nextReadId`) and the existing `read_cancel` path, the real
// `api.migrationPlans` and `api.migrationPlan` on the wire, and the saved settings and
// native visibility facts the D.5/D.6 views use. No second id pool, no hidden fetch, no
// second frame.
//
// The section shows one page at a time, and each page owns exactly one read: the list's
// `useMigrationPlansRead` per (target, 'approvals'), a drill-in's `useMigrationPlanRead`
// per (target, 'plan', namespace, name) — namespace and name as separate key parts, so
// two equal names in different namespaces never share an answer. The views are separate
// mounts: opening a plan unmounts the list's read and going back unmounts the drill-in's
// — each hiding cancels its own in-flight read exactly — and no page polls for content
// nobody is looking at. The host is keyed by the target (ShellTab), so a tab's mount
// never answers for another target, and a new mount starts at the list: a stale target or
// row result cannot land after navigation.
//
// The section exposes NO write surface: there is no approve, no reject, no decision
// flow anywhere — the header controls are the read screens' own (the Live switch, the
// state line, a manual Refresh), and the drill-in's one control is Back.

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
import { PageHeader } from '../../components/PageHeader';
import { StatePanel } from '../../components/StatePanel';
import { StatusPill } from '../../components/StatusPill';
import { Switch } from '../../components/Switch';
import {
  migrationPlans as migrationPlansWire,
  migrationPlan as migrationPlanWire,
} from '../../ipc/api';
import type { LiveRead } from '../../ipc/generated/LiveRead';
import type { MigrationPlanDetail } from '../../ipc/generated/MigrationPlanDetail';
import type { NotifierInfo } from '../../ipc/generated/NotifierInfo';
import type { Refresh } from '../../ipc/generated/Refresh';
import type { UiError } from '../../ipc/generated/UiError';
import type { WindowVisibility } from '../../ipc/generated/WindowVisibility';
import type { Scope } from '../../ipc/lifecycle';
import { relativeAge } from '../../state/ages';
import { useMigrationPlanRead, useMigrationPlansRead } from '../../state/approvals';
import { NOTIFIER_INFO_KEY } from '../../state/inbox';
import { isLivePolling } from '../../state/live';
import { useSettings } from '../../state/settings';
import { useTabActive } from '../../state/tab';
import { useWindowVisibility } from '../../state/windowVisibility';
import type { AccessActions } from '../access/AccessState';
import { useTargetFlows } from '../flows';
import type { ReadTabPreviewOwner } from '../readTab/ReadTabPreview';
import { ApprovalsQueue, ApprovalsScreen } from './ApprovalsScreen';
import { MigrationApproveFlow } from './MigrationApproveFlow';
import { MigrationRejectFlow } from './MigrationRejectFlow';
import { PlanDetailScreen } from './PlanDetailScreen';

/** What the gates answer while the OS has said nothing: closed, and never a claimed fact. */
const NOT_KNOWN: WindowVisibility = { visible: false, minimized: null };

export interface ApprovalsScreenHostProps {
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

/** The drill-in's own navigation state: the exact namespace+name the list row carried. */
interface OpenPlan {
  readonly namespace: string;
  readonly name: string;
}

/** The active approval request anchored to the exact selected namespace/name and viewed detail. */
interface ApproveAsk {
  readonly namespace: string;
  readonly name: string;
  readonly detail: MigrationPlanDetail;
  readonly seq: number;
}

/** Facts every page of this section shares: the owner, the gates, the clocks, the Shell's
 *  handlers and the section's guarded commands. Plain data — no behaviour of its own. */
interface SectionFacts {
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
  /** A manual refresh for the page that renders it; the gate is re-checked, latest. */
  readonly guardedRefresh: (refetch: () => Promise<unknown>) => void;
  /** A command through the Shell's handlers; inert while blocked, hidden or ended. */
  readonly runCommand: (action: () => void) => void;
  readonly flows: ReturnType<typeof useTargetFlows>;
  readonly onOpenTarget: () => void;
  readonly onSecurity: () => void;
}

/** The read view the screens take, straight off the query's own state — the same mapping
 *  the D.5 frame makes (an error outranks older data; nothing is reclassified). */
function readView<T>(
  query: UseQueryResult<LiveRead<T>>,
  owner: ReadTabPreviewOwner,
):
  | { readonly status: 'pending' }
  | { readonly status: 'error'; readonly error: UiError }
  | { readonly status: 'ready'; readonly value: LiveRead<T> } {
  if (query.isError) return { status: 'error', error: owner.errorOf(query.error) };
  if (query.data !== undefined) return { status: 'ready', value: query.data };
  return { status: 'pending' };
}

/**
 * The shown page's header chrome, from its own query: the freshness fact, the polling
 * gate, the state line, the Live switch, the manual Refresh and the access panels'
 * actions. One definition, both pages — each mounts it with its own query, so the
 * controls always say what the shown page does.
 */
function useApprovalsReadChrome<T>(
  query: UseQueryResult<LiveRead<T>>,
  facts: SectionFacts,
  onExtraRefresh?: () => void,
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
      <Button
        onClick={() =>
          facts.guardedRefresh(() => {
            onExtraRefresh?.();
            return query.refetch();
          })
        }
        disabled={!refreshOpen}
      >
        Refresh
      </Button>
    </div>
  );
  // The access panels' actions, the Shell's own handlers; retry is this page's refresh.
  const actions: AccessActions = {
    retry: () =>
      facts.guardedRefresh(() => {
        onExtraRefresh?.();
        return query.refetch();
      }),
    doctor: () => facts.runCommand(() => facts.flows.doctor(facts.target)),
    openTarget: () => facts.runCommand(facts.onOpenTarget),
    toolchain: () => facts.runCommand(() => facts.flows.toolchain()),
    security: () => facts.runCommand(facts.onSecurity),
  };
  return { controls, actions, polling, fetching, lastReadAt, refreshOpen };
}

/** The drill-in: its own read keyed ['live', target, 'plan', namespace, name], mounted only
 *  while this exact address is open — going back (or the section's end) unmounts it and
 *  cancels its in-flight read exactly. The address rides as two separate identity parts,
 *  so two equal names in different namespaces are two different reads and one address's
 *  answer can never be shown for another's. */
function PlanView({
  facts,
  open,
  onBack,
  onApprove,
  approveDisabled,
  onReject,
  rejectDisabled,
  embedded = false,
}: {
  facts: SectionFacts;
  open: OpenPlan;
  onBack: () => void;
  onApprove: (namespace: string, name: string, detail: MigrationPlanDetail) => void;
  approveDisabled: boolean;
  onReject: (namespace: string, name: string, detail: MigrationPlanDetail) => void;
  rejectDisabled: boolean;
  embedded?: boolean;
}): ReactNode {
  const { owner } = facts;
  const query = useMigrationPlanRead({
    target: owner.target,
    namespace: open.namespace,
    name: open.name,
    migrationPlan: migrationPlanWire,
    nextReadId: owner.nextReadId,
    readCancel: owner.readApi.readCancel,
    onCancelError: owner.onCancelError,
    refresh: facts.refresh,
    live: facts.live,
    visibility: facts.visibility,
    pauseHidden: facts.pauseHidden,
  });
  const chrome = useApprovalsReadChrome(query, facts);
  return (
    <PlanDetailScreen
      target={owner.target}
      namespace={open.namespace}
      name={open.name}
      lastContact={facts.lastContact}
      now={facts.now}
      actions={chrome.actions}
      read={readView(query, owner)}
      fetching={chrome.fetching}
      polling={chrome.polling}
      lastReadAt={chrome.lastReadAt}
      refreshOpen={chrome.refreshOpen}
      onBack={onBack}
      onApprove={(detail) => onApprove(open.namespace, open.name, detail)}
      approveDisabled={approveDisabled}
      onReject={(detail) => onReject(open.namespace, open.name, detail)}
      rejectDisabled={rejectDisabled}
      liveControl={embedded ? undefined : chrome.controls}
      embedded={embedded}
    />
  );
}

export function ApprovalsScreenHost({
  owner,
  live,
  onLiveChange,
  onOpenTarget,
  onSecurity,
  blocked,
}: ApprovalsScreenHostProps): ReactNode {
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
  // query cache, never a second fetch and never faked to now.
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

  // The manual refresh reads the latest committed facts, never its render's snapshot;
  // `refetch` bypasses the query's enabled, so the gate is checked here, latest.
  const aliveRef = useRef(true);
  useEffect(() => {
    aliveRef.current = true;
    return () => {
      aliveRef.current = false;
    };
  }, []);
  useEffect(() => scope.onGone(() => (aliveRef.current = false)), [scope]);
  const gateRef = useRef<{
    active: boolean;
    visibility: WindowVisibility;
    pauseHidden: boolean;
    blocked: boolean;
    closed: boolean;
  } | null>(null);
  useEffect(() => {
    gateRef.current = {
      active,
      visibility: gate,
      pauseHidden,
      blocked,
      closed: closed || scope.gone(),
    };
  });
  const guardedRefresh = useCallback((refetch: () => Promise<unknown>): void => {
    const facts = gateRef.current;
    if (facts === null) return;
    if (!aliveRef.current || facts.closed || facts.blocked) return;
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
    void refetch().catch(() => undefined);
  }, []);

  // The commands' latest facts: an overlay (blocked) or a hidden tab leaves them inert.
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

  const facts = useMemo<SectionFacts>(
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

  // The section's own navigation state: the list, or the one exact plan open now. The host
  // is keyed by the target (ShellTab), so a tab's mount never answers for another target,
  // and a new mount starts at the list — a stale row's address can never survive a target
  // switch, and the drill-in's identity is the row's own namespace+name, never a re-search.
  const [open, setOpen] = useState<OpenPlan | null>(null);
  const [approveAsk, setApproveAsk] = useState<ApproveAsk | null>(null);
  const [rejectAsk, setRejectAsk] = useState<ApproveAsk | null>(null);
  const nextApproveSeq = useRef(0);

  const refreshApprovalReads = useCallback(
    (namespace: string, name: string): void => {
      void client.invalidateQueries({ queryKey: ['live', owner.target, 'approvals'] });
      void client.invalidateQueries({ queryKey: ['live', owner.target, 'plan', namespace, name] });
    },
    [client, owner.target],
  );

  const listQuery = useMigrationPlansRead({
    target: owner.target,
    migrationPlans: migrationPlansWire,
    nextReadId: owner.nextReadId,
    readCancel: owner.readApi.readCancel,
    onCancelError: owner.onCancelError,
    refresh,
    live,
    visibility: gate,
    pauseHidden,
  });
  const refreshSelectedPlan = useCallback(() => {
    if (open === null) return;
    void client.invalidateQueries({
      queryKey: ['live', owner.target, 'plan', open.namespace, open.name],
    });
  }, [client, owner.target, open]);
  const listChrome = useApprovalsReadChrome(listQuery, facts, refreshSelectedPlan);
  const listRead = readView(listQuery, owner);
  const rows =
    listRead.status === 'ready' &&
    listRead.value.reach.status === 'reached' &&
    listRead.value.report !== null
      ? listRead.value.report
      : null;

  if (rows === null || rows.length === 0) {
    return (
      <ApprovalsScreen
        target={owner.target}
        lastContact={lastContact}
        now={now}
        actions={listChrome.actions}
        read={listRead}
        fetching={listChrome.fetching}
        polling={listChrome.polling}
        lastReadAt={listChrome.lastReadAt}
        refreshOpen={listChrome.refreshOpen}
        onOpenPlan={(namespace, name) => {
          if (!owner.scope.gone()) setOpen({ namespace, name });
        }}
        liveControl={listChrome.controls}
      />
    );
  }

  return (
    <div className="page approvals-page">
      <PageHeader
        title="Approvals"
        size={22}
        sub={`MigrationPlans held on ${owner.target} — opening a plan only reads it.`}
        actions={listChrome.controls}
      />
      <div className="approvals-split">
        <ApprovalsQueue
          rows={rows}
          selected={open}
          onSelect={(namespace, name) => {
            if (!owner.scope.gone()) setOpen({ namespace, name });
          }}
        />
        {open === null ? (
          <div className="approvals-detail-pane">
            <StatePanel
              tone="neutral"
              title="Select a migration plan"
              text="Choose a plan from the queue on the left to inspect its detected changes, scope rules, and approval status. Opening a plan only reads it."
            />
          </div>
        ) : (
          <PlanView
            key={`${open.namespace}/${open.name}`}
            embedded
            facts={facts}
            open={open}
            approveDisabled={blocked || closed || approveAsk !== null || rejectAsk !== null}
            onApprove={(namespace, name, detail) => {
              runCommand(() => {
                nextApproveSeq.current += 1;
                setApproveAsk({ namespace, name, detail, seq: nextApproveSeq.current });
              });
            }}
            rejectDisabled={blocked || closed || approveAsk !== null || rejectAsk !== null}
            onReject={(namespace, name, detail) => {
              runCommand(() => {
                nextApproveSeq.current += 1;
                setRejectAsk({ namespace, name, detail, seq: nextApproveSeq.current });
              });
            }}
            onBack={() => {
              if (!owner.scope.gone()) setOpen(null);
            }}
          />
        )}
      </div>
      {approveAsk !== null && !closed && !blocked && (
        <MigrationApproveFlow
          key={`approve-${approveAsk.seq}`}
          target={owner.target}
          namespace={approveAsk.namespace}
          name={approveAsk.name}
          viewedDetail={approveAsk.detail}
          onRan={() => refreshApprovalReads(approveAsk.namespace, approveAsk.name)}
          onCheckStatus={() => {
            refreshApprovalReads(approveAsk.namespace, approveAsk.name);
          }}
          onClose={() => setApproveAsk(null)}
        />
      )}
      {rejectAsk !== null && !closed && !blocked && (
        <MigrationRejectFlow
          key={`reject-${rejectAsk.seq}`}
          target={owner.target}
          namespace={rejectAsk.namespace}
          name={rejectAsk.name}
          viewedDetail={rejectAsk.detail}
          onRan={() => refreshApprovalReads(rejectAsk.namespace, rejectAsk.name)}
          onCheckStatus={() => {
            refreshApprovalReads(rejectAsk.namespace, rejectAsk.name);
          }}
          onClose={() => setRejectAsk(null)}
        />
      )}
    </div>
  );
}
