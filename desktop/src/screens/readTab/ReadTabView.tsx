// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The real Shell's target-tab view for the three D.5 read sections (WI-816): the accepted
// ReadTabPreview frame (screens/readTab/ReadTabPreview.tsx) with every input the Shell owes
// it, wired to what the app already has — no second frame, no testing-only mount, no new
// engine. One ReadTabView renders per target tab for `overview`, `nodes` and `platform` (the
// same component instance across the three, so the controlled live switch and node selection
// survive a section change); the session tab's section drives it, the Shell sidebar's own
// items navigate through the Shell's dispatch, and the Overview node drill carries the chosen
// node through that same dispatch — never beside it.
//
// Inputs, each from its accepted source:
//   - owner: the Shell's per-tab read owner (state/shellTabs), allocated outside React on
//     committed navigation actions; `null` renders the frame's fallback and nothing else.
//   - visibility: the app-lifetime native facts (state/windowVisibility); `null` — the OS has
//     said nothing yet — is handed to the gates as "not known": no poll is scheduled and no
//     fact about the window is claimed anywhere. The frame's contract keeps its
//     `WindowVisibility` shape; this is the one place unknown becomes a closed gate.
//   - refresh/pauseHidden: the saved settings with their existing defaults while unread.
//   - lastContact: the native pulse shared query (`notifier_info`, the Inbox's own key);
//     `null` means unknown or never — never faked to now.
//   - machineSku: the target's own report (`target_show`, the accepted live query); `null`
//     shows Unknown, never a guess from a node's capacity.
//   - now: the display clock, this component's own timer — never an ambient read inside a
//     render — and the age words stay honest as it ticks.
//
// Actions (AccessState's AccessActions) go through the Shell's existing handlers: doctor and
// toolchain are the D.3 app overlays (screens/flows), retry re-runs this target's live reads
// under the same gate the header's Refresh honours, and "Open the target" is this tab's own
// Target section. A refused node cleanup goes to the owner's sink, as the factory requires.

import { useQueryClient } from '@tanstack/react-query';
import {
  type ReactNode,
  useCallback,
  useEffect,
  useRef,
  useState,
  useSyncExternalStore,
} from 'react';
import type { NotifierInfo } from '../../ipc/generated/NotifierInfo';
import type { Refresh } from '../../ipc/generated/Refresh';
import type { WindowVisibility } from '../../ipc/generated/WindowVisibility';
import { NOTIFIER_INFO_KEY } from '../../state/inbox';
import { isLivePolling } from '../../state/live';
import type { D5ReadTabSection } from '../../state/readTab';
import { useSettings } from '../../state/settings';
import { useTabActive } from '../../state/tab';
import { useTargetReport } from '../../state/targets';
import { useWindowVisibility } from '../../state/windowVisibility';
import type { AccessActions } from '../access/AccessState';
import { useTargetFlows } from '../flows';
import { ReadTabPreview, type ReadTabPreviewOwner } from './ReadTabPreview';

/** What the gates answer while the OS has said nothing: closed, and never a claimed fact. */
const NOT_KNOWN: WindowVisibility = { visible: false, minimized: null };

export interface ReadTabViewProps {
  /** This tab's target, for the screens' titles and every action on it. */
  readonly target: string;
  /** The Shell-built owner for this tab's key; `null` renders the frame's fallback. */
  readonly owner: ReadTabPreviewOwner | null;
  /** The session tab's section, controlled. */
  readonly section: D5ReadTabSection;
  /**
   * Navigate this tab to one of the three read sections (the Shell's dispatch): the
   * sidebar's own items and the Overview node drill both come through here.
   */
  readonly onSectionChange: (section: D5ReadTabSection) => void;
  /** The tab's Live switch, held by the session (absent is on); survives hides and renames. */
  readonly live: boolean;
  readonly onLiveChange: (live: boolean) => void;
  /** "Open the target": this tab's own Target section, through the Shell's dispatch. */
  readonly onOpenTargetSection: () => void;
  /** The store-refused panel's Security route (the Shell's showSecurity). */
  readonly onSecurity: () => void;
  readonly blocked: boolean;
}

export function ReadTabView({
  target,
  owner,
  section,
  onSectionChange,
  live,
  onLiveChange,
  onOpenTargetSection,
  onSecurity,
  blocked,
}: ReadTabViewProps): ReactNode {
  const flows = useTargetFlows();
  const client = useQueryClient();
  const active = useTabActive();
  const visibility = useWindowVisibility();
  const settings = useSettings().data;
  const refresh = (settings?.refresh ?? '5') as Refresh;
  const pauseHidden = settings?.pauseHidden ?? true;
  const [selectedNode, setSelectedNode] = useState<string | null>(null);
  const [now, setNow] = useState(() => Date.now());
  const commands = useRef<{ owner: ReadTabPreviewOwner | null; active: boolean } | null>(null);
  useEffect(() => {
    commands.current = { owner, active: active && !blocked };
    return () => {
      commands.current = null;
    };
  });
  const run = (action: () => void) => {
    if (owner === null || owner.scope.gone()) return;
    if (commands.current?.owner !== owner || !commands.current.active) return;
    action();
  };

  // The display clock: ages tick without any read, query or event behind them.
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 30_000);
    return () => clearInterval(timer);
  }, []);

  // The gate the frame's reads and this view's retry both honour: the window's pause, with
  // the unknown answering closed until the OS has spoken (B81).
  const gate: WindowVisibility = visibility ?? NOT_KNOWN;

  // A pause entry stops this tab's foreground interest once: the pending reads cancel (the
  // cache is kept — a cancel reverts, it does not drop), the owner and its inspection stay.
  // Tab hides cancel through the foundation's own effect; this is the window's pause alone.
  const windowPaused = !isLivePolling({
    tabActive: true,
    live: true,
    visibility: gate,
    pauseHidden,
  });
  useEffect(() => {
    if (!windowPaused || owner === null || owner.scope.gone()) return;
    void client.cancelQueries({ queryKey: ['live', target] });
  }, [windowPaused, client, target, owner]);

  // Subscribe to cache data without installing another queryFn on the Shell-owned query.
  const subscribe = useCallback(
    (changed: () => void) => client.getQueryCache().subscribe(changed),
    [client],
  );
  const snapshot = () => client.getQueryData<NotifierInfo>(NOTIFIER_INFO_KEY) ?? null;
  const notifier = useSyncExternalStore(subscribe, snapshot);
  const pulse = notifier?.targets.find((entry) => entry.target === target);
  const lastContact = pulse?.lastContact ?? null;

  // The machine the target is set to, as its own report says; absent is Unknown.
  const report = useTargetReport(target);
  const machineSku = report.data?.serverType ?? null;

  const actions: AccessActions = {
    // The accepted frame supplies its scope- and section-guarded read.refresh below.
    retry: () => {},
    doctor: () => run(() => flows.doctor(target)),
    openTarget: () => run(onOpenTargetSection),
    toolchain: () => run(() => flows.toolchain()),
    security: () => run(onSecurity),
  };

  return (
    <ReadTabPreview
      owner={owner}
      unlocked={owner !== null}
      section={section}
      onSectionChange={onSectionChange}
      live={live}
      onLiveChange={onLiveChange}
      selectedNode={selectedNode}
      onSelectNode={setSelectedNode}
      now={now}
      lastContact={lastContact}
      actions={actions}
      visibility={gate}
      refresh={refresh}
      pauseHidden={pauseHidden}
      interactionBlocked={blocked}
      machineSku={machineSku}
      enablePlatformMutations
    />
  );
}
