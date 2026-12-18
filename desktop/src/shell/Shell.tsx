// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Layout variant A (brief §2, §4.3): the title bar with the tabs, then one view per tab, the
// Targets view and the Security view (WI-476: the target store's protection). Each view sits in
// an <Activity>: a hidden tab keeps its screen state (section, scroll, open dialogs), its effects
// stop, and its overlays hide with it. Each request to show the Security view mounts its page
// anew (its key is the count of requests), so the page reads again and takes the focus even when
// the view is shown already. Settings is the app's own overlay, over every view. The shortcuts
// listen on the window. While the OS offers no way to verify the owner, a notice under the title
// bar says the app lock is off, on every view. The app's own overlays (the add-target wizard,
// Doctor, the store lock's flows and what they open: AppOverlays.tsx) render over every view,
// outside the views' Activities; while one is open the tab strip is inert, a tab click or close
// is ignored, and every shortcut but Lock waits, while the title bar's caption buttons stay
// live. The window gaining the focus reads app_info again, and lock_info where the Security
// page shows it: a terminal may have put the store back in files meanwhile. So does Rust's word
// that its re-read found the store changed (STORE_CHANGED, D.4a F17), with no focus.
// Each tab view has a scope (ipc/lifecycle.ts) that ends when the tab closes, however it closes,
// and Settings one that ends when it closes: what their screens started goes with them. Never on
// an effect cleanup: a hidden tab's Activity runs those without the tab closing.
import { hashKey, useQueryClient } from '@tanstack/react-query';
import { getCurrentWindow } from '@tauri-apps/api/window';
import {
  Activity,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useReducer,
  useRef,
  useState,
  useSyncExternalStore,
} from 'react';
import { WarningCircleIcon } from '../components/icons';
import { NoticePermissionUnlockAsk } from '../components/NoticePermissionUnlockAsk';
import { ToastViewport, useToast } from '../components/Toast';
import { addScaffoldSuggest, appValidate, readCancel, scaffoldPrepare } from '../ipc/api';
import { onNavigate, onStoreChanged } from '../ipc/events';
import type { LiveRead } from '../ipc/generated/LiveRead';
import type { Refresh } from '../ipc/generated/Refresh';
import type { StatusReport } from '../ipc/generated/StatusReport';
import { newScope, type ScopeHandle } from '../ipc/lifecycle';
import { useListRefresh } from '../ipc/listRefresh';
import { refreshList, useOperations } from '../ipc/operations';
import type { ScaffoldWires } from '../screens/apps/scaffold/port';
import { ScaffoldFlow } from '../screens/apps/scaffold/ScaffoldFlow';
import { ValidateManifestFlow } from '../screens/apps/validate/ValidateManifestFlow';
import { InboxView, ShellInboxBell } from '../screens/inbox/InboxView';
import { SecurityPage } from '../screens/security/SecurityPage';
import { TargetsPage } from '../screens/targets/TargetsPage';
import { ToolchainPanel } from '../screens/toolchain/ToolchainPanel';
import { useInboxActions, useShellInbox } from '../state/inbox';
import { refreshMs } from '../state/live';
import { lockOff, lockOffMessage, noAuthNotice, useLockActions } from '../state/lock';
import { rereadLock } from '../state/lockInfo';
import { usePlatform } from '../state/platform';
import type { ForegroundStatusView } from '../state/pulsePresentation';
import { ScopeContext, useScope } from '../state/scope';
import { INITIAL_SESSION, type SessionAction, type TargetTab } from '../state/session';
import { useSessionResumeHandle } from '../state/sessionResume';
import { useSettings } from '../state/settings';
import { acceptShownOverviewStatus } from '../state/shellPulse';
import { createShellTabOwners, nextAppReadId, type ShellTabOwners } from '../state/shellTabs';
import { shortcutFor } from '../state/shortcuts';
import { AppOverlayContext, useAppOverlayHost } from './AppOverlays';
import { ClusterMeta } from './ClusterMeta';
import { EndedAwayNotices } from './EndedAway';
import { ScreenShown } from './reveal';
import { SettingsDialog } from './SettingsDialog';
import { ShellTab } from './ShellTab';
import { Sidebar } from './Sidebar';
import { TabStrip } from './TabStrip';
import { TitleBar } from './TitleBar';
import { ViewFrame } from './ViewFrame';

const report = (what: string) => (error: unknown) => {
  console.error(`${what} failed:`, error);
};

/**
 * The named target's Overview status read (WI-971), as the one query cache holds it — a
 * passive subscription, the notifier row hook's own pattern (state/notifier.ts): no query
 * observer, no second owner, no new ask; the tab's mounted read stays the entry's only
 * fetcher, and the notice is delivered off the render phase. The FULL state object is the
 * snapshot — stable between updates, replaced on every change of this entry, data or not —
 * so a retained error (a failed refetch keeps old data while the state refuses), a new
 * fetch or an invalidation re-renders this decision, not only data changes. The verdict is
 * the pure acceptance (state/shellPulse): retained error, non-reached, wrong target or
 * report, unknown count and an age past the cadence all answer null — the pulse's own
 * honest words stand. The session clock ticks only while a candidate answer stands (a
 * paused or hidden read can age out with no store change to announce it); no render-phase
 * clock read, and never the report's carried wall time.
 */
function useShownOverviewStatus(
  target: string | null,
  cadenceMs: number,
): ForegroundStatusView | null {
  const client = useQueryClient();
  const key = useMemo(
    () => (target === null ? null : (['live', target, 'status'] as const)),
    [target],
  );
  const subscribe = useCallback(
    (onChange: () => void) => {
      if (key === null) return () => undefined;
      const hash = hashKey(key);
      const queued = new Set<ReturnType<typeof setTimeout>>();
      const unsubscribe = client.getQueryCache().subscribe((event) => {
        if (event.query.queryHash !== hash) return;
        const timer = setTimeout(() => {
          queued.delete(timer);
          onChange();
        }, 0);
        queued.add(timer);
      });
      return () => {
        unsubscribe();
        for (const timer of queued) clearTimeout(timer);
        queued.clear();
      };
    },
    [client, key],
  );
  const queryState = useSyncExternalStore(
    subscribe,
    () => (key === null ? null : (client.getQueryState(key) ?? null)),
    () => null,
  );
  const [now, setNow] = useState<number | null>(null);
  const hasCandidate = queryState !== null && queryState.data !== undefined;
  useEffect(() => {
    if (!hasCandidate) {
      setNow(null);
      return undefined;
    }
    setNow(Date.now());
    // The tick keeps pace with the cadence it polices (the display clock's 30 s ceiling):
    // a lapse is announced at most one cadence after the receipt went stale. A fresh
    // receipt needs no restart — the next tick reads the new age, whatever it is.
    const tick = Math.max(1_000, Math.min(30_000, cadenceMs));
    const timer = setInterval(() => setNow(Date.now()), tick);
    return () => {
      clearInterval(timer);
    };
  }, [hasCandidate, cadenceMs]);
  return useMemo(() => {
    if (target === null || queryState === null || now === null) return null;
    return acceptShownOverviewStatus(
      {
        status: queryState.status,
        data: queryState.data as LiveRead<StatusReport> | undefined,
        dataUpdatedAt: queryState.dataUpdatedAt,
      },
      { target, now, cadenceMs },
    );
  }, [target, queryState, now, cadenceMs]);
}

export function Shell() {
  const info = usePlatform();
  const { os } = info;
  const [session, setSession] = useState(INITIAL_SESSION);
  const scope = useRef(useScope()).current;
  const app = useAppOverlayHost();
  const operations = useOperations();
  const running = useMemo(
    () =>
      new Set(
        [...operations.values()].flatMap((op) =>
          op.summary?.state === 'running' && op.summary.target !== null ? [op.summary.target] : [],
        ),
      ),
    [operations],
  );

  // The targets with a tab: their cards on the Targets view switch to it.
  const openTargets = useMemo(() => new Set(session.tabs.map((tab) => tab.target)), [session.tabs]);

  // A plain container. Only navigation events allocate or retire its resource owners.
  const tabOwners = useRef<ShellTabOwners | null>(null);
  if (tabOwners.current === null) tabOwners.current = createShellTabOwners(scope);
  const owners = tabOwners.current;
  const sessionResume = useSessionResumeHandle();
  const dispatch = useCallback(
    (action: SessionAction) => {
      const next = owners.dispatch(action);
      if (next !== null) {
        sessionResume?.remember(next);
        setSession(next);
      }
    },
    [owners, sessionResume],
  );

  useLayoutEffect(() => {
    const saved = sessionResume?.peek();
    if (saved !== null && saved !== undefined && saved.tabs.length > 0) {
      dispatch({ type: 'restore', tabs: saved.tabs, activeTabKey: saved.activeTabKey });
    }
  }, [dispatch, sessionResume]);

  // Settings' scope while it is open: its close ends it.
  const [settings, setSettings] = useState<ScopeHandle | null>(null);
  const settingsRef = useRef<ScopeHandle | null>(null);
  const { lock: lockNow } = useLockActions();
  const toast = useToast();
  // Not in effect, the lock is not offered: Lock is disabled and Mod+L says why instead.
  const savedSettings = useSettings().data;
  const off = lockOff(
    info.auth.available,
    savedSettings?.lockEnabled,
    info.secrets.protected,
    info.auth.unavailable,
  );
  // D.4a D25: on a protected store the notice says confirmations ask for the lock password.
  const notice = noAuthNotice(info.auth.available, info.secrets.protected, info.auth.unavailable);
  const showTargets = useCallback(
    () => dispatch({ type: 'show', view: { kind: 'targets' } }),
    [dispatch],
  );
  // The Inbox's opens (WI-815): an app overlay waits both, as the tab strip's are waited.
  // The Inbox's own navigation goes through the same wrapper, so an entry that opens a
  // target's tab allocates its read owner exactly like a card or the tab strip would.
  const inbox = useShellInbox();
  // The session's one notifier answer (WI-839): its pulses go to the Targets page and the tab
  // strip as plain props, matched downstream by the target's name. While this session's owner
  // has not answered — or a lock has ended it — there are no pulses at all: the screens show
  // their own honest unavailable display, and no child of Shell reads, asks or subscribes.
  const pulses = inbox.notifier.isSuccess ? inbox.notifier.data.targets : undefined;
  // The shown Overview tab's own reached read (WI-971), for the strip: a fresh foreground
  // count must not leave the tab's badge unknown just because the notifier's own store
  // refused (B23/B37). The facts come from the SAME query cache the tab's mounted read owns
  // — a passive look, the row hook's pattern (state/notifier), never a second observer and
  // never a new ask — and only this session's, live tab on its Overview section: no other
  // tab, no other section, nothing across a lock, wears them.
  const view = session.view;
  const shownTab =
    view.kind === 'tab' ? (session.tabs.find((tab) => tab.key === view.key) ?? null) : null;
  const shownOwner = shownTab !== null ? owners.ownerOf(shownTab.key) : null;
  const foregroundTarget =
    shownTab !== null &&
    shownTab.section === 'overview' &&
    shownOwner !== null &&
    !shownOwner.scope.gone()
      ? shownTab.target
      : null;
  // The cadence the read itself keeps (the saved refresh, its default while unread) is the
  // freshness horizon: the sourced facts stand in accord with cadence, and a read paused by
  // the window or the switch ages out of them instead of masquerading as current.
  const foreground = useShownOverviewStatus(
    foregroundTarget,
    refreshMs((savedSettings?.refresh ?? '5') as Refresh),
  );
  const { showInbox, openEntry } = useInboxActions(dispatch, session.tabs, app.open);
  const bell = <ShellInboxBell count={inbox.unreadCount} inert={app.open} onOpen={showInbox} />;
  // Each request to show the Security view counts, and the page is keyed by the count: every
  // request mounts it anew, so it reads again and takes the focus even when the view is shown
  // already — Settings opened from that view's own sidebar gives the focus back to its
  // Settings button as it closes, and no <Activity> reveal follows (finding F4).
  const [securityShows, countSecurityShow] = useReducer((n: number) => n + 1, 0);
  const showSecurity = useCallback(() => {
    if (scope.gone()) return;
    countSecurityShow();
    dispatch({ type: 'show', view: { kind: 'security' } });
  }, [dispatch, scope]);
  const openSettings = useCallback(() => {
    if (scope.gone() || settingsRef.current !== null) return;
    const handle = newScope(scope);
    settingsRef.current = handle;
    setSettings(handle);
  }, [scope]);
  const closeSettings = useCallback(() => {
    settingsRef.current?.end();
    settingsRef.current = null;
    setSettings(null);
  }, []);
  // Settings' Security row (WI-476): Settings closes — its scope ends with it — and the
  // Security view shows.
  const securityFromSettings = useCallback(() => {
    closeSettings();
    showSecurity();
  }, [closeSettings, showSecurity]);
  // The Targets view's standalone Validate route (WI-1132): the one validate panel this
  // global view opens, over every view like the wizard and Doctor. Its port rides the
  // REAL `app_validate` door (WI-1131) with the window's ONE app-unique ReadId allocator
  // and the existing `read_cancel` — the same allocator the tab owners use, so no id ever
  // repeats across reads — and answers about a folder only: no target, no cluster
  // traffic, no write. The missing-cue outcome's install route is the toolchain panel.
  const validateWires = useMemo(
    () => ({
      appValidate,
      readCancel,
      nextReadId: nextAppReadId,
      onCancelError: report('read_cancel failed'),
    }),
    [],
  );
  const showValidate = useCallback(() => {
    if (scope.gone()) return;
    app.show((close) => (
      <ValidateManifestFlow
        wires={validateWires}
        onInstallHint={() =>
          app.show((toolchainClose) => <ToolchainPanel onClose={toolchainClose} />)
        }
        onClose={close}
      />
    ));
  }, [app, scope, validateWires]);
  // The Targets view's standalone Scaffold route (WI-1135): the one scaffold panel this
  // global view opens, over every view beside the Validate door — reachable with no
  // clusters and no Applications, because scaffolding answers about a folder, never a
  // target. Its port rides the REAL doors (the shared `add_scaffold_suggest` detection
  // beside the STANDALONE `scaffold_prepare`, WI-1089/WI-1134) with the window's ONE
  // app-unique ReadId allocator and the existing `read_cancel`; the prepare's held plan
  // runs once through the existing manager on this overlay's scope. No target traffic, no
  // registration — the panel's own review and confirm own every write.
  const scaffoldWires = useMemo<ScaffoldWires>(
    () => ({
      addScaffoldSuggest,
      scaffoldPrepare,
      readCancel,
      nextReadId: nextAppReadId,
      onCancelError: report('read_cancel failed'),
    }),
    [],
  );
  const showScaffold = useCallback(() => {
    if (scope.gone()) return;
    app.show((close) => <ScaffoldFlow wires={scaffoldWires} auth={info.auth} onClose={close} />);
  }, [app, scope, scaffoldWires, info.auth]);
  const lock = useCallback(() => {
    if (off !== null) {
      toast({ message: lockOffMessage(off), icon: WarningCircleIcon });
      return;
    }
    lockNow().catch(report('lock_now'));
  }, [off, toast, lockNow]);

  useEffect(() => {
    refreshList().catch(report('op_list'));
  }, []);

  // A terminal can put the store's secrets back in files under the unlocked app (`lock off`),
  // and no lock transition says so: Rust re-reads the store when the window gains the focus,
  // and so does the page — app_info, and lock_info where the Security page shows it (a query
  // nobody shows is only marked stale). D.4a surface §5.1, critic G15. The Shell is in no
  // <Activity>: this cleanup runs only when it unmounts (the lock, the quit), as the keydown
  // listener's below does, and it ends no read and no plan.
  const client = useQueryClient();
  useEffect(() => {
    const unlisten = getCurrentWindow().onFocusChanged(({ payload: focused }) => {
      if (focused) rereadLock(client);
    });
    // Rust's idle tick, or any re-read, found the store changed (D.4a F17).
    const store = onStoreChanged(() => rereadLock(client));
    return () => {
      unlisten.then((off) => off()).catch(report('unlisten'));
      store.then((off) => off()).catch(report('unlisten'));
    };
  }, [client]);

  // The native approval's click (WI-986): NAVIGATE{target,section} rides the same route the
  // Inbox's own open does (WI-815), so the event reuses the target's tab or opens it exactly
  // once — never a duplicate, never a move of the active-but-wrong one — and an open app
  // overlay waits as it waits a bell click. The Shell mounts only unlocked (LockGate owns the
  // gate), so the listener lives with this mount: the lock and the quit take it down with the
  // session, and nothing of a torn-down shell answers.
  useEffect(() => {
    const navigate = onNavigate(({ target, section }) => openEntry(target, section));
    return () => {
      navigate.then((off) => off()).catch(report('unlisten'));
    };
  }, [openEntry]);

  useListRefresh();

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      const action = shortcutFor(event, os);
      if (action === null) return;
      event.preventDefault();
      // An app overlay is open: the window waits behind it, the lock alone does not.
      if (app.open && action !== 'lock') return;
      if (action === 'targets') showTargets();
      else if (action === 'settings') openSettings();
      else lock();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [os, showTargets, openSettings, lock, app.open]);

  const sidebar = (tab: TargetTab | null, view?: 'targets' | 'security') => (
    <Sidebar
      os={os}
      tab={tab}
      info={info}
      onNavigate={(section) => {
        if (tab !== null) dispatch({ type: 'navigate', key: tab.key, section });
      }}
      onShowTargets={showTargets}
      onSecurity={showSecurity}
      {...(view !== undefined && { view })}
      onLock={lock}
      lockDisabled={off !== null}
      onSettings={openSettings}
      {...(tab !== null && { meta: <ClusterMeta target={tab.target} /> })}
    />
  );

  return (
    <AppOverlayContext value={app.show}>
      <div className="app">
        <TitleBar os={os} actions={bell}>
          <TabStrip
            tabs={session.tabs}
            view={session.view}
            os={os}
            running={running}
            pulses={pulses}
            foreground={foreground}
            inert={app.open}
            onShow={(view) => {
              if (!app.open) dispatch({ type: 'show', view });
            }}
            onClose={(key) => {
              if (!app.open) dispatch({ type: 'closeTab', key });
            }}
            onNewTab={() => {
              if (!app.open) showTargets();
            }}
          />
        </TitleBar>
        {notice !== null && (
          <p className="shell-notice" role="note">
            {notice}
          </p>
        )}
        {/* The first unlock's notification-permission ask (WI-995): app-level, over every view,
            gone at the next lock and inert until WI-993 binds the port. */}
        <NoticePermissionUnlockAsk />
        <div className="shell-body">
          {session.tabs.map((tab) => (
            <ShellTab
              key={tab.key}
              tab={tab}
              shown={session.view.kind === 'tab' && session.view.key === tab.key}
              owner={owners.ownerOf(tab.key)}
              sidebar={sidebar(tab)}
              blocked={app.open || settings !== null}
              onAction={dispatch}
              onSecurity={showSecurity}
            />
          ))}
          <Activity mode={session.view.kind === 'targets' ? 'visible' : 'hidden'}>
            <ViewFrame>
              {sidebar(null, 'targets')}
              <main className="main">
                <TargetsPage
                  openTargets={openTargets}
                  pulses={pulses}
                  onSecurity={showSecurity}
                  onValidateManifest={showValidate}
                  onScaffoldProject={showScaffold}
                  onOpen={(target) =>
                    dispatch({ type: 'openTarget', target, key: crypto.randomUUID() })
                  }
                  onRemoved={(target) => dispatch({ type: 'targetRemoved', target })}
                />
              </main>
            </ViewFrame>
          </Activity>
          <Activity mode={session.view.kind === 'security' ? 'visible' : 'hidden'}>
            <ViewFrame>
              {sidebar(null, 'security')}
              <main className="main">
                <SecurityPage key={securityShows} />
              </main>
            </ViewFrame>
          </Activity>
          <InboxView
            shown={session.view.kind === 'inbox'}
            sidebar={sidebar(null)}
            inbox={inbox}
            onOpen={openEntry}
          />
          {settings !== null && (
            <ScopeContext value={settings.scope}>
              <SettingsDialog onClose={closeSettings} onSecurity={securityFromSettings} />
            </ScopeContext>
          )}
          {app.overlays}
          <EndedAwayNotices />
          <ToastViewport />
        </div>
        <ScreenShown />
      </div>
    </AppOverlayContext>
  );
}
