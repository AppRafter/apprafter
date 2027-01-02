// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Applications section's host (WI-1054, WI-1058): the one component ShellTab mounts for
// the apps section, joining the pure screens to the read foundation exactly as ReadTabView
// joins the D.5 frame — the tab-level owner's OWN scope, the window's ONE app-unique ReadId
// allocator (`owner.nextReadId`) and the existing `read_cancel` path, the real `api.appList`
// and `api.appStatus` on the wire, and the saved settings and native visibility facts the
// D.5 view uses. No second id pool, no hidden fetch, no second frame.
//
// The section shows one page at a time, and each page owns exactly one read: the list's
// `useAppsListRead` per (target, 'apps'), a drill-in's `useAppStatusRead` per (target,
// 'app-status', registration, pick). The views are separate mounts, so opening a
// registration unmounts the list's read and going back unmounts the drill-in's — each
// hiding cancels its own in-flight read exactly (the foundation's identity key), and no
// page polls for content nobody is looking at. The drill-in's identity carries the
// registration and the workload pick (null included) as separate key parts, so one
// registration's answer can never be shown for another's.
//
// The header controls are the read screens' own, one set per shown page: the session's
// per-tab Live switch (through the Shell's dispatch), the paused word where the window
// holds the loop, the state line in the frame's words, and a manual Refresh whose gate is
// the polling gate plus the owner's lifetime, honestly disabled when any of it is closed.
// The access panels' actions are the Shell's own handlers — retry is the shown page's own
// guarded refresh — and a blocked interaction or an ended owner leaves every command inert.
// The section's one write-shaped entry (WI-1086) is the list's Add application: the owner's
// wizard mounted as a view overlay, whose review/confirm/readback (AddAppFlow) rides this
// host's ids, cancel path and list query — no second manager anywhere.

import type { UseQueryResult } from '@tanstack/react-query';
import { useQueryClient } from '@tanstack/react-query';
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
import { StatusPill } from '../../components/StatusPill';
import { Switch } from '../../components/Switch';
import {
  addScaffoldPrepare as addScaffoldPrepareWire,
  addScaffoldSuggest as addScaffoldSuggestWire,
  addSourceInspect as addSourceInspectWire,
  appAddHints as appAddHintsWire,
  appList as appListWire,
  appStatus as appStatusWire,
  appValidate as appValidateWire,
  opStartAppAddPrepare,
  opStartAppLogs,
  opStartAppOpen,
  scaffoldPrepare as scaffoldPrepareWire,
} from '../../ipc/api';
import type { LiveRead } from '../../ipc/generated/LiveRead';
import type { NotifierInfo } from '../../ipc/generated/NotifierInfo';
import type { Refresh } from '../../ipc/generated/Refresh';
import type { UiError } from '../../ipc/generated/UiError';
import type { WindowVisibility } from '../../ipc/generated/WindowVisibility';
import type { Scope } from '../../ipc/lifecycle';
import { useOverlay } from '../../shell/ViewFrame';
import { relativeAge } from '../../state/ages';
import { type AppLogsCleanupFailure, createAppLogsPort, useAppLogs } from '../../state/appLogs';
import { type AppOpenCleanupFailure, createAppOpenPort, useAppOpen } from '../../state/appOpen';
import {
  type AppListScope,
  DEFAULT_APP_LIST_SCOPE,
  useAppStatusRead,
  useAppsListRead,
} from '../../state/apps';
import { NOTIFIER_INFO_KEY } from '../../state/inbox';
import { isLivePolling } from '../../state/live';
import { usePlatform } from '../../state/platform';
import { useSettings } from '../../state/settings';
import { useTabActive } from '../../state/tab';
import { useWindowVisibility } from '../../state/windowVisibility';
import type { AccessActions } from '../access/AccessState';
import { useTargetFlows } from '../flows';
import type { ReadTabPreviewOwner } from '../readTab/ReadTabPreview';
import type { AppLogsPanelWiring } from './AppLogsPanel';
import type { AppOpenPanelWiring } from './AppOpenPanel';
import { AppStatusScreen } from './AppStatusScreen';
import { AppsScreen } from './AppsScreen';
import { AddAppFlow } from './add/AddAppFlow';
import { sourceInspectOf } from './add/adapter';
import { addHintsOf } from './add/hints';
import type { RegistrationReadback } from './add/model';
import type { AppRemoveAsk, AppRemoveWiring } from './remove/AppRemove';
import { AppRemoveFlow } from './remove/AppRemoveFlow';
import type { AppRestartAsk, AppRestartWiring } from './restart/AppRestart';
import { AppRestartFlow } from './restart/AppRestartFlow';
import type { AppRollbackAsk, AppRollbackWiring } from './rollback/AppRollback';
import { AppRollbackFlow } from './rollback/AppRollbackFlow';
import type {
  AppRotateCredentialsAsk,
  AppRotateCredentialsWiring,
} from './rotate/AppRotateCredentials';
import { AppRotateCredentialsFlow } from './rotate/AppRotateCredentialsFlow';
import { ScaffoldFlow } from './scaffold/ScaffoldFlow';
import type { AppUnpinAsk, AppUnpinWiring } from './unpin/AppUnpin';
import { AppUnpinFlow } from './unpin/AppUnpinFlow';
import { ValidateManifestFlow } from './validate/ValidateManifestFlow';

/** What the gates answer while the OS has said nothing: closed, and never a claimed fact. */
const NOT_KNOWN: WindowVisibility = { visible: false, minimized: null };

export interface AppNavigationTarget {
  readonly registration?: string | undefined;
  readonly workload?: string | undefined;
  readonly project?: string | undefined;
  readonly namespace?: string | undefined;
}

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
  /** Optional one-shot deep-link target supplied when jumping from another section (e.g. Data). */
  readonly initialTarget?: (AppNavigationTarget & { readonly nonce: number }) | null | undefined;
  readonly onConsumeInitialTarget?: (() => void) | undefined;
}

/** True from the moment the scope has ended, re-rendering when it does (and if it did). */
function useScopeGone(scope: Scope): boolean {
  const subscribe = useCallback(
    (onStoreChange: () => void) => scope.onGone(onStoreChange),
    [scope],
  );
  return useSyncExternalStore(subscribe, () => scope.gone());
}

/** The drill-in's own navigation state: the registration, and the workload pick within it
 *  (`null` is the registration alone). The pick is part of the read's identity. */
interface OpenRegistration {
  readonly registration: string;
  readonly workload: string | null;
}

/** The section's READ scope (WI-1158): the list's visibility choices, lifted to the
 *  section so a drill-in keeps the SAME scope its row was surfaced under — back and
 *  forth never re-scopes, and a wider browse never leaks into another page's reads. */
type SectionScope = AppListScope;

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
 * The shown page's header chrome, from its own query: the freshness fact (the frame's
 * WI-963 line — this page's reached read's own `at`, retained across a later failure, per
 * owner and target, never across either), the polling gate, the state line, the Live
 * switch, the manual Refresh and the access panels' actions. One definition, both pages —
 * each mounts it with its own query, so the controls always say what the shown page does.
 */
function useAppsReadChrome<T>(
  query: UseQueryResult<LiveRead<T>>,
  facts: SectionFacts,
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
  // B81: the window's own pause, independent of the switch — with Live ON but the window
  // hidden (or not yet reported), the loop is paused and the header says so beside the switch.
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
    </div>
  );
  // The access panels' actions, the Shell's own handlers; retry is this page's refresh.
  const actions: AccessActions = {
    retry: () => facts.guardedRefresh(() => query.refetch()),
    doctor: () => facts.runCommand(() => facts.flows.doctor(facts.target)),
    openTarget: () => facts.runCommand(facts.onOpenTarget),
    toolchain: () => facts.runCommand(() => facts.flows.toolchain()),
    security: () => facts.runCommand(facts.onSecurity),
  };
  return { controls, actions, polling, fetching, lastReadAt, refreshOpen };
}

/** The Applications list: its own read, keyed ['live', target, 'apps', …scope], mounted only while
 *  no registration is open — its hiding (the drill-in's open) cancels its in-flight read. The
 *  scope controls are the page's own (WI-1158): changing them changes the query's identity, so
 *  the new scope reads anew and the old key's in-flight read is given up — never a cached or
 *  coalesced answer crossing scopes. */
function AppsListView({
  facts,
  scope,
  initialFilter,
  onScopeChange,
  onOpenRegistration,
  onAddApplication,
  onValidateManifest,
  onScaffoldProject,
}: {
  facts: SectionFacts;
  scope: SectionScope;
  initialFilter?: string | undefined;
  onScopeChange: (scope: SectionScope) => void;
  onOpenRegistration: (registration: string) => void;
  onAddApplication: () => void;
  onValidateManifest: () => void;
  onScaffoldProject: () => void;
}): ReactNode {
  const { owner } = facts;
  const query = useAppsListRead({
    target: owner.target,
    scope,
    appList: appListWire,
    nextReadId: owner.nextReadId,
    readCancel: owner.readApi.readCancel,
    onCancelError: owner.onCancelError,
    refresh: facts.refresh,
    live: facts.live,
    visibility: facts.visibility,
    pauseHidden: facts.pauseHidden,
  });
  const chrome = useAppsReadChrome(query, facts);
  return (
    <AppsScreen
      target={owner.target}
      lastContact={facts.lastContact}
      now={facts.now}
      actions={chrome.actions}
      read={readView(query, owner)}
      fetching={chrome.fetching}
      polling={chrome.polling}
      lastReadAt={chrome.lastReadAt}
      refreshOpen={chrome.refreshOpen}
      scope={scope}
      onScopeChange={onScopeChange}
      onOpenRegistration={onOpenRegistration}
      onAddApplication={onAddApplication}
      onValidateManifest={onValidateManifest}
      onScaffoldProject={onScaffoldProject}
      initialFilter={initialFilter}
      liveControl={chrome.controls}
    />
  );
}

/** The drill-in: its own read keyed ['live', target, 'app-status', registration, pick, …scope],
 *  mounted only while this exact identity is open — going back (or the section's end)
 *  unmounts it and cancels its in-flight read exactly. The read runs under the SAME scope the
 *  list surfaced the row with (WI-1158), and the row's eligibility to use the existing
 *  operations is the ANSWER's own fact — never the list scope: an actionable `apps` row stays
 *  actionable while its list is browsed wider, and a row outside the default visibility reads
 *  as its own explicit read-only details (no write or stream section advertised at all, the
 *  truthful state said where the facts are). */
function AppStatusView({
  facts,
  scope,
  open,
  onBack,
  onChooseWorkload,
  onOpenRegistration,
  onRemoveAsk,
  onRestartAsk,
  onRotateCredentialsAsk,
  onRollbackAsk,
  onUnpinAsk,
}: {
  facts: SectionFacts;
  scope: SectionScope;
  open: OpenRegistration;
  onBack: () => void;
  onChooseWorkload: (workload: string | null) => void;
  onOpenRegistration: (registration: string) => void;
  onRemoveAsk: (ask: AppRemoveAsk) => void;
  onRestartAsk: (ask: AppRestartAsk) => void;
  onRotateCredentialsAsk: (ask: AppRotateCredentialsAsk) => void;
  onRollbackAsk: (ask: AppRollbackAsk) => void;
  onUnpinAsk: (ask: AppUnpinAsk) => void;
}): ReactNode {
  const { owner } = facts;
  const query = useAppStatusRead({
    target: owner.target,
    registration: open.registration,
    workload: open.workload,
    scope,
    appStatus: appStatusWire,
    nextReadId: owner.nextReadId,
    readCancel: owner.readApi.readCancel,
    onCancelError: owner.onCancelError,
    refresh: facts.refresh,
    live: facts.live,
    visibility: facts.visibility,
    pauseHidden: facts.pauseHidden,
  });
  const chrome = useAppsReadChrome(query, facts);
  const read = readView(query, owner);
  // The write/stream sections answer ONLY where the read itself found the registration
  // inside the default visibility the operations verify (WI-1158): anything else — the
  // read still pending, a refusal, another scope's row, an unmanaged or wrong-project
  // registration — is the explicit read-only state, with no control advertised that the
  // operations' own exact checks would refuse.
  const operationsEligible =
    read.status === 'ready' &&
    read.value.reach.status === 'reached' &&
    read.value.report !== null &&
    read.value.report.registration === 'found' &&
    read.value.report.status.operationsEligible;
  const readOnly = !operationsEligible;
  // An overlay, a hidden tab or an ended owner leaves the page's own commands inert too.
  const inert = facts.blocked || facts.closed || owner.scope.gone();
  // The Logs section's port and lifetime (WI-1063): the real `op_start_app_logs`, the owner's
  // rejection conversion, and the owner's sink for a refused cleanup call. The port binds the
  // canonical operations store; the hook owns at most one run for this registration+pick.
  const logsPort = useMemo(
    () =>
      createAppLogsPort({
        start: opStartAppLogs,
        errorOf: owner.errorOf,
        onCleanupError: (failure: AppLogsCleanupFailure) => owner.onCancelError(failure.reason),
      }),
    [owner.errorOf, owner.onCancelError],
  );
  const logs = useAppLogs({
    target: owner.target,
    registration: open.registration,
    workload: open.workload,
    port: logsPort,
  });
  const logsWiring: AppLogsPanelWiring = {
    state: logs.state,
    lines: logs.view?.lines ?? [],
    hasView: logs.view !== undefined,
    form: logs.form,
    onForm: logs.setForm,
    askOpen: !inert && logs.tailOpen,
    stopOpen: !inert && logs.stopOpen,
    onAsk: (follow, pod) => {
      if (!inert) logs.ask(follow, pod);
    },
    onStop: () => {
      if (!inert) logs.stop();
    },
  };
  // The Open section's port and lifetime (WI-1068): the real `op_start_app_open`, the
  // owner's rejection conversion, and the owner's sink for a refused cleanup call. The
  // canonical operations store stays the ONE manager — this hook owns at most one forward
  // for this registration+pick, and no second one exists anywhere.
  const openPort = useMemo(
    () =>
      createAppOpenPort({
        start: opStartAppOpen,
        errorOf: owner.errorOf,
        onCleanupError: (failure: AppOpenCleanupFailure) => owner.onCancelError(failure.reason),
      }),
    [owner.errorOf, owner.onCancelError],
  );
  const openState = useAppOpen({
    target: owner.target,
    registration: open.registration,
    workload: open.workload,
    port: openPort,
  });
  const openWiring: AppOpenPanelWiring = {
    state: openState.state,
    lines: openState.view?.lines ?? [],
    hasView: openState.view !== undefined,
    form: openState.form,
    onForm: openState.setForm,
    askOpen: !inert && openState.portsOpen,
    stopOpen: !inert && openState.stopOpen,
    stopping: openState.stopping,
    ready: openState.ready,
    readyUrl: openState.readyUrl,
    onAsk: (openBrowser) => {
      if (!inert) openState.ask(openBrowser);
    },
    onStop: () => {
      if (!inert) openState.stop();
    },
    onContinue:
      openState.unhealthyEnd === null
        ? null
        : () => {
            if (!inert) openState.continueAnyway();
          },
  };
  // The Remove section's wiring (WI-1100): the one real review hand-off, gated like every
  // other command on this page. The ask is exactly the choices the dialog took — the route
  // and the owner do the rest.
  const removeWiring: AppRemoveWiring = {
    onReview: (ask) => {
      if (!inert) onRemoveAsk(ask);
    },
  };
  // The Restart section's wiring (WI-1111): the one real review hand-off, gated like every
  // other command on this page. The ask is exactly the explicit one/every choice the section
  // took, over the read's own registration — the route and the owner do the rest.
  const restartWiring: AppRestartWiring = {
    onReview: (ask) => {
      if (!inert) onRestartAsk(ask);
    },
  };
  const rotateCredentialsWiring: AppRotateCredentialsWiring = {
    onOpen: (ask) => {
      if (!inert) onRotateCredentialsAsk(ask);
    },
  };
  // The Rollback section's wiring (WI-1117): the one real review hand-off, gated like every
  // other command on this page. The ask is exactly the explicit scope + destination choices
  // the dialog took, over the read's own registration — the route and the owner do the rest.
  const rollbackWiring: AppRollbackWiring = {
    onReview: (ask) => {
      if (!inert) onRollbackAsk(ask);
    },
  };
  // The Unpin section's wiring (WI-1125): the one real prepare hand-off, gated like every
  // other command on this page. The ask is exactly the subject the section resolved — the
  // read's own registration and the one workload by its own name — the route and the owner
  // do the rest.
  const unpinWiring: AppUnpinWiring = {
    onPrepare: (ask) => {
      if (!inert) onUnpinAsk(ask);
    },
  };
  return (
    <AppStatusScreen
      target={owner.target}
      registration={open.registration}
      workload={open.workload}
      lastContact={facts.lastContact}
      now={facts.now}
      actions={chrome.actions}
      read={read}
      fetching={chrome.fetching}
      polling={chrome.polling}
      lastReadAt={chrome.lastReadAt}
      refreshOpen={chrome.refreshOpen}
      readOnly={readOnly}
      onBack={() => {
        if (!inert) onBack();
      }}
      onChooseWorkload={(name) => {
        if (!inert) onChooseWorkload(name);
      }}
      // The sibling rows' exact ask (WI-1161): the same open state change the list's row
      // click makes — the SAME target (this host is keyed by it) and the SAME read scope
      // (WI-1158) — so the drill-in that opens is exactly the sibling this page showed.
      onOpenRegistration={(name) => {
        if (!inert) onOpenRegistration(name);
      }}
      liveControl={chrome.controls}
      logs={logsWiring}
      open={openWiring}
      remove={removeWiring}
      restart={restartWiring}
      rotateCredentials={rotateCredentialsWiring}
      rollback={rollbackWiring}
      unpin={unpinWiring}
    />
  );
}

export function AppsScreenHost({
  owner,
  live,
  onLiveChange,
  onOpenTarget,
  onSecurity,
  blocked,
  initialTarget,
  onConsumeInitialTarget,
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

  // The manual refresh reads the latest committed facts, never its render's snapshot: the
  // owner stops at its unmount and at its scope's end, whoever still holds the handler.
  // `refetch` bypasses the query's enabled, so the gate is checked here, latest, with the
  // live switch forced on: a manual refresh works with the switch off, and still honours
  // the tab, the window and the saved minimized pause. The page that renders the Refresh
  // hands in its own refetch; the gates are the section's.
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

  // The commands' latest facts: an overlay (blocked) or a hidden tab leaves them inert, and
  // a handler kept from an earlier render never starts an ended owner's work.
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

  const facts: SectionFacts = {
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
  };

  // The section's own navigation state: the list, or the one registration + pick open now.
  // The host is keyed by the target (ShellTab), so a tab's mount never answers for another
  // target, and a new mount starts at the list. The READ scope (WI-1158) is the section's
  // own state too — the list's controls set it and the drill-in inherits it, so back and
  // forth never re-scopes a read; a new mount starts at the default (the CLI's own default
  // read). The Add flow's Check Applications (WI-1164) sets it too, deliberately: the exact
  // registration the review derived reads in the exact reviewed AppProject's scope. The
  // Remove overlay's state lives above this navigation (WI-1100): it is THIS host's
  // overlay, so the result stays visible past the confirm's close, past the detail page's
  // refresh, and past the row reading back missing.
  const [open, setOpen] = useState<OpenRegistration | null>(() => {
    const reg = initialTarget?.registration?.trim();
    if (reg !== undefined && reg.length > 0) {
      return { registration: reg, workload: initialTarget?.workload ?? null };
    }
    return null;
  });
  const [listScope, setListScope] = useState<SectionScope>(() => {
    const project = initialTarget?.project?.trim();
    if (project !== undefined && project.length > 0 && project !== DEFAULT_APP_LIST_SCOPE.project) {
      return { project, allProjects: false, allManaged: false };
    }
    return DEFAULT_APP_LIST_SCOPE;
  });
  const [initialFilter, setInitialFilter] = useState<string | undefined>(() => {
    const reg = initialTarget?.registration?.trim();
    const wl = initialTarget?.workload?.trim();
    if ((reg === undefined || reg.length === 0) && wl !== undefined && wl.length > 0) {
      return wl;
    }
    return undefined;
  });
  const lastConsumedNonce = useRef<number | null>(null);
  useEffect(() => {
    if (initialTarget === null || initialTarget === undefined) return;
    if (lastConsumedNonce.current === initialTarget.nonce) return;
    lastConsumedNonce.current = initialTarget.nonce;
    const reg = initialTarget.registration?.trim();
    const wl = initialTarget.workload?.trim();
    const project = initialTarget.project?.trim();
    if (reg !== undefined && reg.length > 0) {
      setOpen({ registration: reg, workload: wl !== undefined && wl.length > 0 ? wl : null });
      if (
        project !== undefined &&
        project.length > 0 &&
        project !== DEFAULT_APP_LIST_SCOPE.project
      ) {
        setListScope({ project, allProjects: false, allManaged: false });
      }
      setInitialFilter(undefined);
    } else if (wl !== undefined && wl.length > 0) {
      setOpen(null);
      setInitialFilter(wl);
    }
    onConsumeInitialTarget?.();
  }, [initialTarget, onConsumeInitialTarget]);
  // The drill-in's own query re-read (read-only, never a resend), keyed by its identity —
  // shared by every flow that hands a navigation to the section.
  const refreshStatus = useCallback(
    (registration: string, workload: string | null) => {
      void client.invalidateQueries({
        queryKey: ['live', owner.target, 'app-status', registration, workload],
      });
    },
    [client, owner.target],
  );

  // The Add-application mount (WI-1086): the list's one write-shaped entry, as a view
  // overlay of this section — it hides with its tab, and its overlay scope is what holds
  // a review plan and cancels its reads (the wizard's inspections and the flow's fresh
  // review re-read ride the SAME owner ids and the existing read_cancel; the list
  // readback is this section's own query reading again, never a resend). The inspect port
  // is the real client (WI-1081) adapted onto the wizard's shape; the Generate mount is
  // the real scaffold command surface (WI-1089/WI-1091): `add_scaffold_suggest` beside
  // `add_scaffold_prepare` over the same owner ids and cancel path — the flow's Generate
  // modal rides it, and no second manager exists anywhere.
  const showOverlay = useOverlay();
  const inspect = useMemo(
    () =>
      sourceInspectOf({
        addSourceInspect: addSourceInspectWire,
        readCancel: owner.readApi.readCancel,
        nextReadId: owner.nextReadId,
        onCancelError: owner.onCancelError,
      }),
    [owner.readApi.readCancel, owner.nextReadId, owner.onCancelError],
  );
  const generate = useMemo(
    () => ({
      addScaffoldSuggest: addScaffoldSuggestWire,
      addScaffoldPrepare: addScaffoldPrepareWire,
      readCancel: owner.readApi.readCancel,
      nextReadId: owner.nextReadId,
      onCancelError: owner.onCancelError,
    }),
    [owner.readApi.readCancel, owner.nextReadId, owner.onCancelError],
  );
  // The Add form's target-hints port (WI-1163): the real `app_add_hints` over the
  // SAME owner ids and cancel path as every read here — the flow asks it once per
  // mount with this route's target and retires it with the overlay. Best-effort by
  // shape: absent or refused hints block nothing and are never the prepare's
  // prerequisite.
  const hints = useMemo(
    () =>
      addHintsOf({
        appAddHints: appAddHintsWire,
        readCancel: owner.readApi.readCancel,
        nextReadId: owner.nextReadId,
        onCancelError: owner.onCancelError,
      }),
    [owner.readApi.readCancel, owner.nextReadId, owner.onCancelError],
  );
  const refreshList = useCallback(() => {
    void client.invalidateQueries({ queryKey: ['live', owner.target, 'apps'] });
  }, [client, owner.target]);
  const openAdd = useCallback(() => {
    runCommand(() =>
      showOverlay((close) => {
        // The exact readback (WI-1164), on the confirmed creation and the uncertain
        // verdict alike: the EXACT registration the review derived reads in the EXACT
        // reviewed AppProject's scope — this section's own drill-in query under that
        // scope (the same read the list's scope control selects, WI-1158), never a
        // resend and never a second create: the spent plan cannot run again, and
        // nothing but this read is asked.
        //
        // The owner's own scope/target guards: an ended owner (a lock, a quit, the
        // section's end) navigates nowhere, and a readback naming any other target is
        // refused whole — changing the target before Check never opens the original
        // name on a different target (or at all).
        const exactReadback = (readback: RegistrationReadback): void => {
          if (owner.scope.gone() || readback.target !== owner.target) return;
          close();
          setOpen({ registration: readback.registration, workload: null });
          setListScope({
            project: readback.project,
            allProjects: false,
            allManaged: false,
          });
          refreshStatus(readback.registration, null);
        };
        return (
          <AddAppFlow
            target={owner.target}
            inspect={inspect}
            prepare={opStartAppAddPrepare}
            generate={generate}
            hints={hints}
            refreshList={refreshList}
            onRegistered={exactReadback}
            onCheckApplications={exactReadback}
            onClose={close}
          />
        );
      }),
    );
  }, [runCommand, showOverlay, owner, inspect, generate, hints, refreshList, refreshStatus]);

  // The standalone Validate mount (WI-1132): the section's one route to the Validate
  // panel, ABOVE the read's states — validating needs neither a workload pick nor a
  // reached cluster. The panel rides the REAL `app_validate` door (WI-1131) over the SAME
  // owner ids and the existing read_cancel as every other read here: no second manager,
  // no writes, no cluster traffic — it answers about a folder, never a target. The
  // missing-cue outcome's install route is the section's toolchain flow.
  const validate = useMemo(
    () => ({
      appValidate: appValidateWire,
      readCancel: owner.readApi.readCancel,
      nextReadId: owner.nextReadId,
      onCancelError: owner.onCancelError,
    }),
    [owner.readApi.readCancel, owner.nextReadId, owner.onCancelError],
  );
  const openValidate = useCallback(() => {
    runCommand(() =>
      showOverlay((close) => (
        <ValidateManifestFlow
          wires={validate}
          onInstallHint={() => flows.toolchain()}
          onClose={close}
        />
      )),
    );
  }, [runCommand, showOverlay, validate, flows]);

  // The standalone Scaffold mount (WI-1135): the section's one route to the Scaffold
  // panel, ABOVE the read's states beside the Validate door — scaffolding answers about a
  // folder, never a target, and its one write waits behind the panel's own review and
  // confirm. The panel rides the REAL doors (the shared `add_scaffold_suggest` detection
  // beside the STANDALONE `scaffold_prepare`, WI-1089/WI-1134) over the SAME owner ids
  // and the existing read_cancel as every other read here: no second manager, no
  // registration, no cluster traffic.
  const info = usePlatform();
  const scaffold = useMemo(
    () => ({
      addScaffoldSuggest: addScaffoldSuggestWire,
      scaffoldPrepare: scaffoldPrepareWire,
      readCancel: owner.readApi.readCancel,
      nextReadId: owner.nextReadId,
      onCancelError: owner.onCancelError,
    }),
    [owner.readApi.readCancel, owner.nextReadId, owner.onCancelError],
  );
  const openScaffold = useCallback(() => {
    runCommand(() =>
      showOverlay((close) => <ScaffoldFlow wires={scaffold} auth={info.auth} onClose={close} />),
    );
  }, [runCommand, showOverlay, scaffold, info.auth]);

  // The actual Remove mount (WI-1100): the detail ask becomes this host's overlay — the flow
  // prepares against THIS route's explicit target with the selected registration, holds the
  // destructive review on the overlay's scope, and keeps the per-registration result above
  // the row whose disappearance it reports. Check applications closes the overlay, returns
  // to the selected target's list, and lets that list's own query read again — read-only,
  // never a resend. No second manager anywhere: one overlay scope per ask, the owner's ids
  // and cancel path underneath.
  const openRemove = useCallback(
    (ask: AppRemoveAsk) => {
      runCommand(() =>
        showOverlay((close) => (
          <AppRemoveFlow
            target={owner.target}
            ask={ask}
            onCheckApplications={() => {
              close();
              setOpen(null);
              refreshList();
            }}
            onClose={close}
          />
        )),
      );
    },
    [runCommand, showOverlay, owner.target, refreshList],
  );

  // The actual Restart mount (WI-1111): the detail ask becomes this host's overlay — the
  // flow prepares against THIS route's explicit target with the read's own registration and
  // the explicit one/every scope, holds the bounded review on the overlay's scope, and keeps
  // the per-workload receipts above the page whose read the run outran. Check status closes
  // the overlay, keeps the drill-in on the EXACT registration and workload the restart named
  // (a one-workload ask names its own workload; a bundle ask rereads the page's current
  // pick), and triggers that page's own query to read again — read-only, never a resend. No
  // second manager anywhere: one overlay scope per ask, the owner's ids and cancel path
  // underneath.
  const openRestart = useCallback(
    (ask: AppRestartAsk) => {
      runCommand(() => {
        const pick = ask.scope.scope === 'one' ? ask.scope.workload : (open?.workload ?? null);
        showOverlay((close) => (
          <AppRestartFlow
            target={owner.target}
            ask={ask}
            onCheckStatus={() => {
              close();
              setOpen({ registration: ask.registration, workload: pick });
              refreshStatus(ask.registration, pick);
            }}
            onClose={close}
          />
        ));
      });
    },
    [runCommand, showOverlay, owner.target, open, refreshStatus],
  );

  const openRotateCredentials = useCallback(
    (ask: AppRotateCredentialsAsk) => {
      runCommand(() => {
        const pick = open?.workload ?? null;
        showOverlay((close) => (
          <AppRotateCredentialsFlow
            target={owner.target}
            ask={ask}
            onCheckStatus={() => {
              close();
              setOpen({ registration: ask.registration, workload: pick });
              refreshStatus(ask.registration, pick);
            }}
            onClose={close}
          />
        ));
      });
    },
    [runCommand, showOverlay, owner.target, open, refreshStatus],
  );

  // The actual Rollback mount (WI-1117): the detail ask becomes this host's overlay — the
  // flow prepares against THIS route's explicit target with the read's own registration and
  // the explicitly chosen closed scope + destination, holds the bounded review on the
  // overlay's scope, and keeps the ONE write's receipt above the page whose read the run
  // outran. Check status closes the overlay, keeps the drill-in on the EXACT registration,
  // and selects the workload the receipt itself names where it names one — a pin's own
  // workload, even where the card began unpicked; the host never widens a workload ask past
  // what was reviewed (a registration ask keeps the page's current pick, `null` included) —
  // and triggers that page's own query to read again: read-only, never a resend. No second
  // manager anywhere: one overlay scope per ask, the owner's ids and cancel path underneath.
  const openRollback = useCallback(
    (ask: AppRollbackAsk) => {
      runCommand(() => {
        const pagePick = open?.workload ?? null;
        showOverlay((close) => (
          <AppRollbackFlow
            target={owner.target}
            ask={ask}
            onCheckStatus={(receiptPick) => {
              const workload =
                receiptPick ?? (ask.scope.scope === 'workload' ? ask.scope.workload : pagePick);
              close();
              setOpen({ registration: ask.registration, workload });
              refreshStatus(ask.registration, workload);
            }}
            onClose={close}
          />
        ));
      });
    },
    [runCommand, showOverlay, owner.target, open, refreshStatus],
  );

  // The actual Unpin mount (WI-1125): the detail ask becomes this host's overlay — the flow
  // prepares against THIS route's explicit target with the read's own registration and the
  // section's exact workload (never a defaulted one), holds the bounded review on the
  // overlay's scope, and keeps the ONE write's receipt — or the measured no-pin — above the
  // page whose read the run outran. Check status closes the overlay, keeps the drill-in on
  // the EXACT registration and workload the ask named, and triggers that page's own query
  // to read again — read-only, never a resend, never a second write. No second manager
  // anywhere: one overlay scope per ask, the owner's ids and cancel path underneath.
  const openUnpin = useCallback(
    (ask: AppUnpinAsk) => {
      runCommand(() =>
        showOverlay((close) => (
          <AppUnpinFlow
            target={owner.target}
            ask={ask}
            onCheckStatus={() => {
              close();
              setOpen({ registration: ask.registration, workload: ask.workload });
              refreshStatus(ask.registration, ask.workload);
            }}
            onClose={close}
          />
        )),
      );
    },
    [runCommand, showOverlay, owner.target, refreshStatus],
  );

  return open === null ? (
    <AppsListView
      key={owner.target}
      facts={facts}
      scope={listScope}
      initialFilter={initialFilter}
      onScopeChange={setListScope}
      onOpenRegistration={(registration) => setOpen({ registration, workload: null })}
      onAddApplication={openAdd}
      onValidateManifest={openValidate}
      onScaffoldProject={openScaffold}
    />
  ) : (
    <AppStatusView
      key={`${owner.target}/${open.registration}`}
      facts={facts}
      scope={listScope}
      open={open}
      onBack={() => {
        setInitialFilter(undefined);
        setOpen(null);
      }}
      onChooseWorkload={(workload) => setOpen({ ...open, workload })}
      // A sibling's exact click (WI-1161): the same target and list scope — this host
      // holds both — with the new read identity the clicked registration names.
      onOpenRegistration={(registration) => setOpen({ registration, workload: null })}
      onRemoveAsk={openRemove}
      onRestartAsk={openRestart}
      onRotateCredentialsAsk={openRotateCredentials}
      onRollbackAsk={openRollback}
      onUnpinAsk={openUnpin}
    />
  );
}
