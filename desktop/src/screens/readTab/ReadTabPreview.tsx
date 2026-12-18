// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The visible injected mock tab frame (WI-682): one caller-built owner joins the three pure
// D.5 screens to the existing state foundation — `useD5ReadTab` once at tab level and the
// scope-bound node inspection host (WI-681/677/679) — without any App, Shell, sections.screen
// or native registration. The component stays dormant unless it is explicitly rendered with an
// owner and an unlocked gate; nothing here activates a wire, a store or a backend.
//
// Ownership: `createReadTabPreviewOwner` is an EXPLICIT factory the caller runs OUTSIDE React
// render, once per valid unlocked target and tab scope. It builds the actual
// `createNodeInspectionPort` (the canonical operations store by default) and the actual
// `createNodeInspectionHost` exactly once, and the handle it answers carries only the readonly
// facts the frame needs — never the raw controller, no global registry, no framework. The
// scope's own end is the host's only lifecycle fact: hiding, page changes and React cleanups
// never dispose it, and a new unlock supplies a NEW scope and a NEW owner.
//
// The gate: a locked or provisional render (no owner, `unlocked` false) answers the fallback
// and nothing else — the inner owner component with its queries, subscriptions and host is not
// mounted at all, so a locked tab reads no Core fact and starts no node operation. Scope is a
// lifetime, not a grant: the frame provides the owner's scope through the actual ScopeContext
// and invents no auth, no lock listener and no new scope of its own.
//
// Controls: the Live/Paused switch and the live-read Refresh live in the pure screens'
// existing PageHeader `actions` slot (`liveControl`), which survives every primary access
// panel, so one set of controls serves all three pages with no duplicates. Generic section
// navigation is the Shell sidebar's alone (WI-973): the frame renders no section picker of
// its own. The section, the live switch and the node selection are controlled props; the
// manual Refresh is the read owner's section refresh alone and never the node host's; the
// inspection Refresh is the host's explicit refresh alone. The shown-Nodes gate (`section`
// + shown tab + visible window) decides when the frame ASKS the host to open; the host
// itself starts at most once per lifetime and ignores every later ask.

import type { ReactNode } from 'react';
import { useEffect, useId, useRef, useState, useSyncExternalStore } from 'react';
import { AlertCallout } from '../../components/AlertCallout';
import { Button } from '../../components/Button';
import { ErrorPanel } from '../../components/ErrorPanel';
import { PageHeader } from '../../components/PageHeader';
import { StatePanel } from '../../components/StatePanel';
import { StatusPill } from '../../components/StatusPill';
import { Switch } from '../../components/Switch';
import type { D5Api } from '../../ipc/d5-contracts';
import type { ReadId } from '../../ipc/generated/ReadId';
import type { Refresh } from '../../ipc/generated/Refresh';
import type { UiError } from '../../ipc/generated/UiError';
import type { WindowVisibility } from '../../ipc/generated/WindowVisibility';
import type { Scope } from '../../ipc/lifecycle';
import { relativeAge } from '../../state/ages';
import { isLivePolling } from '../../state/live';
import type { NodeInspectionCleanupFailure } from '../../state/nodeInspection';
import { createNodeInspectionHost, type NodeInspectionHost } from '../../state/nodeInspectionHost';
import { createNodeInspectionPort } from '../../state/nodeInspectionOperations';
import { type D5ReadTabApi, type D5ReadTabSection, useD5ReadTab } from '../../state/readTab';
import { ScopeContext } from '../../state/scope';
import { useShownFailure } from '../../state/shownFailure';
import { useTabActive } from '../../state/tab';
import type { AccessActions } from '../access/AccessState';
import { NodePrepModal } from '../nodes/NodePrepModal';
import { NodesScreen } from '../nodes/NodesScreen';
import { OverviewScreen } from '../overview/OverviewScreen';
import { PlatformRescueModal } from '../platform/PlatformModals';
import { PlatformScreen } from '../platform/PlatformScreen';
import { PlatformScreenHost } from '../platform/PlatformScreenHost';
import type { OutcomeMessage } from '../platform/platformCopy';

/**
 * The wire the owner reads and starts through: the four frozen D5 read methods this state leaf
 * composes plus the node inspection's own start — all five injected, no default, no native
 * activation and no sixth method.
 */
export interface ReadTabPreviewApi extends D5ReadTabApi {
  /** `node status`'s start, exactly `D5Api['opStartNodeStatus']`; the port takes it as it is. */
  readonly opStartNodeStatus: D5Api['opStartNodeStatus'];
}

/** What the caller must hand the factory, all of it injected. */
export interface ReadTabPreviewOwnerOptions {
  /** The real unlocked tab scope; its end — however it comes — is the host's end. */
  readonly scope: Scope;
  /** The one target this owner reads and inspects; immutable for the owner's lifetime. */
  readonly target: string;
  /** The five injected wire methods (see `ReadTabPreviewApi`). */
  readonly api: ReadTabPreviewApi;
  /** The ONE app-unique ReadId allocator, shared by every read kind, as the app's own is. */
  readonly nextReadId: () => ReadId;
  /** A rejected read's or operation's reason, as the UiError the views show. */
  readonly errorOf: (reason: unknown) => UiError;
  /** Where a refused `read_cancel`'s reason goes, unmodified and unswallowed. */
  readonly onCancelError: (reason: unknown) => void;
  /** The mandatory sink for refused node cleanup calls (cancel/discard). */
  readonly onCleanupError: (failure: NodeInspectionCleanupFailure) => void;
  /** The completed inspection result's receipt clock; separate from the display clock. */
  readonly receiptNow: () => number;
}

/**
 * One unlocked tab's read-and-inspection owner, built outside React once. Everything on it is
 * readonly: the scope, the immutable target, the four-read wire, the node host and the injected
 * inputs the frame passes through. No raw controller, no global registry, no framework.
 */
export interface ReadTabPreviewOwner {
  readonly scope: Scope;
  readonly target: string;
  readonly readApi: D5ReadTabApi;
  readonly nodeHost: NodeInspectionHost;
  readonly nextReadId: () => ReadId;
  readonly errorOf: (reason: unknown) => UiError;
  readonly onCancelError: (reason: unknown) => void;
}

/**
 * Build one owner: the actual node inspection port (the canonical operations store) and host
 * are constructed here, exactly once, and constructing them reads nothing and starts nothing —
 * the first explicit `open` is the only start. Call this OUTSIDE React render (never in a
 * component body, a memo, a state initializer or an effect): a StrictMode-abandoned render
 * must not register an orphan host, and the caller that owns the scope owns this object's
 * lifetime — the scope's end disposes the host, and nobody's React cleanup has to.
 */
export function createReadTabPreviewOwner(
  options: ReadTabPreviewOwnerOptions,
): ReadTabPreviewOwner {
  const port = createNodeInspectionPort({
    start: (target) => options.api.opStartNodeStatus(target),
    errorOf: options.errorOf,
    onCleanupError: options.onCleanupError,
  });
  const nodeHost = createNodeInspectionHost({
    scope: options.scope,
    target: options.target,
    port,
    now: options.receiptNow,
  });
  return {
    scope: options.scope,
    target: options.target,
    readApi: {
      clusterStatus: (target, id) => options.api.clusterStatus(target, id),
      clusterTop: (target, id) => options.api.clusterTop(target, id),
      platformShow: (target, id) => options.api.platformShow(target, id),
      readCancel: (id) => options.api.readCancel(id),
    },
    nodeHost,
    nextReadId: options.nextReadId,
    errorOf: options.errorOf,
    onCancelError: options.onCancelError,
  };
}

/** The injected mock tab frame's props; everything but the owner's own facts is injected. */
export interface ReadTabPreviewProps {
  /** The caller-built owner; `null` while locked or provisional — the frame invents nothing. */
  readonly owner: ReadTabPreviewOwner | null;
  /**
   * The unlocked gate, decided by the actual LockGate boundary's caller. False (or no owner)
   * renders `lockedFallback` and mounts no owner, query or subscription at all.
   */
  readonly unlocked: boolean;
  /** The section the tab shows now, controlled; survives page cycles and hides by the caller. */
  readonly section: D5ReadTabSection;
  /**
   * The caller's controlled navigation, used by the Overview node drill alone (the chosen
   * node's own move to the Nodes section); generic section switches belong to the Shell
   * sidebar and never to this frame.
   */
  readonly onSectionChange: (section: D5ReadTabSection) => void;
  /** The Live switch, controlled: the screens invent none, and the frame only carries it. */
  readonly live: boolean;
  readonly onLiveChange: (live: boolean) => void;
  /** The host's node selection, controlled; `null` shows the first node of the latest list. */
  readonly selectedNode: string | null;
  readonly onSelectNode: (name: string) => void;
  /** The display clock, updated by the caller — never an ambient Date or timer here. */
  readonly now: number;
  /** The last contact that succeeded before this read; `null` is never shown as 0. */
  readonly lastContact: number | null;
  /** The access panels' actions, injected by the caller as the shell's own are. */
  readonly actions: AccessActions;
  /** The window's visibility as the OS reports it (B81); injected, never listened for. */
  readonly visibility: WindowVisibility;
  /** The saved refresh cadence, passed through to the read owner. */
  readonly refresh: Refresh;
  /** The saved pause-while-hidden switch, passed through to the read owner. */
  readonly pauseHidden: boolean;
  /** The app's overlay makes retained manual actions inert as well as the visible controls. */
  readonly interactionBlocked?: boolean;
  /** The target's machine type from the injected configuration; absent is Unknown, never guessed. */
  readonly machineSku?: string | null;
  /** Rendered instead of the tab while locked or provisional; absent, nothing at all. */
  readonly lockedFallback?: ReactNode;
  /** Enable interactive D.10 platform controls (used by live Shell ReadTabView, omitted in D.5 tests). */
  readonly enablePlatformMutations?: boolean;
}

/**
 * The gate first: while locked or without an owner this answers the fallback and the inner
 * owner component — its queries, its host subscription, its whole subtree — is not mounted,
 * so a locked tab renders no Core fact and starts no node operation. The owner's scope goes
 * through the actual ScopeContext AROUND the tab component, so the read hook consumes the
 * owner's own scope — never a different ambient one — and the host and the reads share one
 * lifetime.
 */
export function ReadTabPreview(props: ReadTabPreviewProps) {
  if (!props.unlocked || props.owner === null) {
    return <>{props.lockedFallback ?? null}</>;
  }
  return (
    <ScopeContext.Provider value={props.owner.scope}>
      <ReadTabPreviewTab {...props} owner={props.owner} />
    </ScopeContext.Provider>
  );
}

type ReadTabPreviewTabProps = Omit<ReadTabPreviewProps, 'owner' | 'unlocked' | 'lockedFallback'> & {
  readonly owner: ReadTabPreviewOwner;
};

/** One unlocked tab: the read owner once, the host's snapshot, and the three pure screens. */
function ReadTabPreviewTab({
  owner,
  section,
  onSectionChange,
  live,
  onLiveChange,
  selectedNode,
  onSelectNode,
  now,
  lastContact,
  actions,
  visibility,
  refresh: cadence,
  pauseHidden,
  interactionBlocked = false,
  machineSku = null,
  enablePlatformMutations = false,
}: ReadTabPreviewTabProps) {
  // The read owner, once at tab level across every section change: one shared Top, one status
  // and one platform query, section-masked live switches, and the guarded section refresh.
  const read = useD5ReadTab({
    target: owner.target,
    section,
    api: owner.readApi,
    nextReadId: owner.nextReadId,
    onCancelError: owner.onCancelError,
    errorOf: owner.errorOf,
    refresh: cadence,
    live,
    visibility,
    pauseHidden,
  });
  // The host's stable snapshot; the controller notifies only on real updates, and after the
  // scope's end it answers the reset idle view — no old facts survive a closed lifetime here.
  const inspection = useSyncExternalStoreSafe(owner.nodeHost);
  const [nodePrepOpen, setNodePrepOpen] = useState(false);
  const [nodePrepDone, setNodePrepDone] = useState<string | null>(null);
  const [nodePrepShown, showNodePrepFailure] = useShownFailure();
  const [rescueOpen, setRescueOpen] = useState(false);
  const [rescueOutcome, setRescueOutcome] = useState<OutcomeMessage | null>(null);
  const active = useTabActive();

  // Only an actually shown Nodes page asks the host to open: the Nodes section shown, this
  // tab the active one, the window visible and not known-minimized (the first SSH check is
  // never started for a hidden or minimized window). The host guards the once: every repeated
  // ask — re-render, show, focus, cadence — is a no-op after the first, and no ask ever
  // cancels or disposes anything.
  const shownNodes =
    section === 'nodes' && active && visibility.visible && visibility.minimized !== true;
  useEffect(() => {
    if (!shownNodes) return;
    owner.nodeHost.open();
  }, [owner.nodeHost, shownNodes]);

  // The inspection Refresh is the host's explicit refresh alone, and its eligibility is the
  // latest COMMITTED layout facts: this section the Nodes one, the tab shown, the window
  // visible. The effect's cleanup marks the commands inactive the moment the layout hides
  // (an Activity hide runs the cleanups) or unmounts, so a handler retained across a hide or
  // a retired owner starts nothing. The host is never disposed from here: the owner scope's
  // own end stays its only lifecycle fact.
  const manualRefreshGateOpen =
    !interactionBlocked &&
    !read.closed &&
    isLivePolling({ tabActive: active, live: true, visibility, pauseHidden });
  const commandsRef = useRef<{ owner: ReadTabPreviewOwner; eligible: boolean; manual: boolean }>({
    owner,
    eligible: false,
    manual: false,
  });
  useEffect(() => {
    commandsRef.current = {
      owner,
      eligible: shownNodes && !interactionBlocked,
      manual: manualRefreshGateOpen,
    };
    return () => {
      commandsRef.current = { owner, eligible: false, manual: false };
    };
  });
  const refreshInspection = () => {
    const facts = commandsRef.current;
    if (facts.owner !== owner) return;
    if (owner.scope.gone()) return;
    if (!facts.eligible) return;
    owner.nodeHost.refresh();
  };
  const refreshRead = () => {
    const facts = commandsRef.current;
    if (facts.owner !== owner || owner.scope.gone() || !facts.manual) return;
    read.refresh();
  };

  // The header controls, one set for all three pages through each screen's `liveControl`
  // slot — it survives every primary access panel. The manual Refresh is the read owner's
  // section refresh (the live switch is forced open for it), never the node host's; its gate
  // is the polling gate plus the owner's lifetime, honestly disabled when any of it is closed.
  //
  // One visible Live/Paused word — the switch's own label, bound to a per-instance id, so two
  // mounted tabs never share one. The state line beside it answers what the switch does not
  // (WI-963): whether the shown section's primary read is polling or fetching right now, and
  // when it last succeeded — the owner's reached read's own `at`, aged by the supplied display
  // clock, retained across a later failure, honestly unavailable where this section and target
  // never reached, and never the notifier's lastContact. A never-read page that is not
  // polling invites the Refresh by name instead of claiming any loading or pause state; a
  // failed read is never presented as fresh.
  const liveSwitchId = useId();
  // B81: the window's own pause, independent of the switch — the same gate the view's
  // cancellation and the manual refresh answer (`live` forced on, the tab taken as shown,
  // since a hidden tab shows no header at all). With Live switched ON but the window hidden
  // (or not yet reported), the live loop is temporarily paused, and the header says so with
  // the paused word beside the switch instead of leaving "Live" to imply reads that do not
  // run; the switch itself keeps saying what it is set to.
  const windowHold = !isLivePolling({ tabActive: true, live: true, visibility, pauseHidden });
  const primaryView =
    section === 'overview'
      ? read.statusRead
      : section === 'nodes'
        ? read.topRead
        : read.platformRead;
  const lastReadAge = read.primaryReadAt === null ? null : relativeAge(read.primaryReadAt, now);
  const readState = (() => {
    if (primaryView.status === 'pending' && read.primaryFetching) return 'Reading…';
    if (lastReadAge === null) {
      if (primaryView.status === 'pending' && !read.polling && manualRefreshGateOpen) {
        return 'Not read yet — press Refresh';
      }
      return read.polling ? 'Polling' : 'Last read unavailable';
    }
    return read.polling ? `Polling · last read ${lastReadAge}` : `Last read ${lastReadAge}`;
  })();
  // One shared frame decision for the paused never-read idle body (WI-963 correction): when
  // the shown section's primary read has never answered AND nothing is reading right now AND
  // the manual Refresh could actually start one (the tab, the window, the saved pause and the
  // owner's lifetime are all open), the frame shows the shared idle body instead of the
  // screen — no section renders a permanent Reading spinner for a page that is not reading.
  // A held or automatic read in flight, any error, fence, access state or cached fact keeps
  // the screen's own body: only the truly idle, never-read page is replaced.
  const idleUnread =
    primaryView.status === 'pending' &&
    !read.primaryFetching &&
    !read.polling &&
    manualRefreshGateOpen;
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
      <Button onClick={refreshRead} disabled={!manualRefreshGateOpen}>
        Refresh
      </Button>
    </div>
  );

  // The B78 fact gates stay inside the pure screens; the frame passes the reads as they are
  // and never reclassifies a reach. The owner's scope was provided around this whole tab
  // component at the gate.
  const accessActions = { ...actions, retry: refreshRead };

  // The Overview's drill-through (WI-964, kept by WI-973): choosing a node by name moves
  // this SAME controlled tab to the Nodes section with exactly that node selected. It goes
  // through the caller's own controlled state — `onSelectNode` then `onSectionChange` — and
  // starts no query and no operation here: the shown Nodes page's own guarded ask remains
  // the only node start. It is the frame's only navigation; every generic section switch is
  // the Shell sidebar's. Like the frame's other commands, an ended owner scope or a blocked
  // interaction leaves the action inert.
  const openNodeFromOverview = (name: string) => {
    if (interactionBlocked || owner.scope.gone()) return;
    onSelectNode(name);
    onSectionChange('nodes');
  };

  // The shared idle body (WI-963 correction): one decision for all three sections, made here
  // in the frame — the section's title and this tab's one control set in the header, and a
  // neutral panel that invites the Refresh by name. It sits before the section screens so the
  // screens' own JSX hunks stay exactly as they are.
  if (idleUnread) {
    const idleActions =
      enablePlatformMutations && section === 'nodes' ? (
        <Button
          onClick={() => {
            showNodePrepFailure(null);
            setNodePrepDone(null);
            setNodePrepOpen(true);
          }}
        >
          Prepare node…
        </Button>
      ) : enablePlatformMutations && section === 'platform' ? (
        <Button
          onClick={() => {
            setRescueOutcome(null);
            setRescueOpen(true);
          }}
        >
          Rescue…
        </Button>
      ) : undefined;
    return (
      <div className="page">
        <PageHeader
          title={section === 'overview' ? 'Overview' : section === 'nodes' ? 'Nodes' : 'Platform'}
          size={22}
          sub="Live is paused, so this page has not read anything yet."
          actions={
            idleActions !== undefined ? (
              <>
                {idleActions}
                {controls}
              </>
            ) : (
              controls
            )
          }
        />
        {nodePrepShown !== null && (
          <ErrorPanel error={nodePrepShown.error} onAction={() => showNodePrepFailure(null)} />
        )}
        {nodePrepDone !== null && (
          <AlertCallout
            tone="ok"
            title="Node preparation completed"
            actions={
              <Button size={26} onClick={() => setNodePrepDone(null)}>
                Dismiss
              </Button>
            }
          >
            {nodePrepDone}
          </AlertCallout>
        )}
        {rescueOutcome !== null && (
          <AlertCallout
            tone={rescueOutcome.tone}
            title={rescueOutcome.title}
            actions={
              <Button size={26} onClick={() => setRescueOutcome(null)}>
                Dismiss
              </Button>
            }
          >
            {rescueOutcome.detail}
          </AlertCallout>
        )}
        <StatePanel
          tone="neutral"
          title="Not read yet"
          text="The Live switch is paused and this page has read nothing so far. Press Refresh to read it now."
        />
        {enablePlatformMutations && section === 'nodes' && nodePrepOpen && (
          <NodePrepModal
            target={owner.target}
            onDone={(summary) => {
              setNodePrepDone(summary);
              refreshInspection();
            }}
            onFailed={(error, change) => showNodePrepFailure(error, change)}
            onClose={() => setNodePrepOpen(false)}
          />
        )}
        {enablePlatformMutations && section === 'platform' && rescueOpen && (
          <PlatformRescueModal
            target={owner.target}
            onDone={(outcome) => {
              setRescueOutcome(outcome);
              refreshRead();
            }}
            onClose={() => setRescueOpen(false)}
          />
        )}
      </div>
    );
  }
  return section === 'overview' ? (
    <OverviewScreen
      target={owner.target}
      now={now}
      lastContact={lastContact}
      actions={accessActions}
      statusRead={read.statusRead}
      topRead={read.topRead}
      machineSku={machineSku}
      onOpenNode={openNodeFromOverview}
      liveControl={controls}
    />
  ) : section === 'nodes' ? (
    <>
      {nodePrepShown !== null && (
        <ErrorPanel error={nodePrepShown.error} onAction={() => showNodePrepFailure(null)} />
      )}
      {nodePrepDone !== null && (
        <AlertCallout
          tone="ok"
          title="Node preparation completed"
          actions={
            <Button size={26} onClick={() => setNodePrepDone(null)}>
              Dismiss
            </Button>
          }
        >
          {nodePrepDone}
        </AlertCallout>
      )}
      <NodesScreen
        target={owner.target}
        now={now}
        lastContact={lastContact}
        actions={accessActions}
        topRead={read.topRead}
        machineSku={machineSku}
        cachedStatus={read.cachedStatus}
        selectedNode={selectedNode}
        onSelectNode={onSelectNode}
        inspection={inspection.inspection}
        inspectionStarting={inspection.starting}
        onRefreshInspection={refreshInspection}
        liveControl={controls}
        {...(enablePlatformMutations && {
          onPrepareNode: () => {
            showNodePrepFailure(null);
            setNodePrepDone(null);
            setNodePrepOpen(true);
          },
        })}
      />
      {enablePlatformMutations && nodePrepOpen && (
        <NodePrepModal
          target={owner.target}
          onDone={(summary) => {
            setNodePrepDone(summary);
            refreshInspection();
          }}
          onFailed={(error, change) => showNodePrepFailure(error, change)}
          onClose={() => setNodePrepOpen(false)}
        />
      )}
    </>
  ) : enablePlatformMutations ? (
    <PlatformScreenHost
      target={owner.target}
      now={now}
      lastContact={lastContact}
      actions={accessActions}
      read={read.platformRead}
      liveControl={controls}
      onRefreshPlatform={refreshRead}
    />
  ) : (
    <PlatformScreen
      target={owner.target}
      now={now}
      lastContact={lastContact}
      actions={accessActions}
      read={read.platformRead}
      liveControl={controls}
    />
  );
}

/** The host snapshot through `useSyncExternalStore`; the host's own functions are stable. */
function useSyncExternalStoreSafe(host: NodeInspectionHost) {
  return useSyncExternalStore(host.subscribe, host.snapshot);
}
