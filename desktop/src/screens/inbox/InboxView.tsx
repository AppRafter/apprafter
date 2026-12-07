// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Notifications view (WI-793, live over IPC since WI-815): what the title bar's bell opens,
// showing the Shell's ONE Inbox owner's state (state/inbox.ts — the view consumes it; it reads
// nothing, listens for nothing and counts nothing itself). Loading says so; a refusal is the
// refusal — Rust's own words and a Retry, never an empty list; ready is the accepted pure
// InboxPanel (WI-786) with the producer's entries, the whole-list unread total and the
// notifier's own state as the banner word (the accepted copy; a store refusal carries its
// reason's own message). The bell is the entry (the sidebar gains no item); the sidebar itself
// stays the Shell's, with the Targets and Security footer working as anywhere. The view keeps
// its place in an <Activity> like every view — its state lives in the owner above it, so a
// hidden view keeps nothing of its own worth keeping — and wraps itself in a ViewFrame beside
// its sidebar. Shown, the focus goes to the title (a PageHeader h1 with tabindex -1), so a
// keyboard user lands on the page and normal Tab navigation continues from there. Locked, the
// whole view is gone with the shell: the gate holds neither page nor bell.
import type { ReactNode } from 'react';
import { Activity, useEffect, useRef } from 'react';
import { Button } from '../../components/Button';
import { InboxBell } from '../../components/InboxBell';
import { WarningCircleIcon } from '../../components/icons';
import { PageHeader } from '../../components/PageHeader';
import { StatePanel } from '../../components/StatePanel';
import { uiErrorOf } from '../../ipc/api';
import type { NavigationSection } from '../../ipc/generated/NavigationSection';
import type { NotifierInfo } from '../../ipc/generated/NotifierInfo';
import type { UiError } from '../../ipc/generated/UiError';
import { ViewFrame } from '../../shell/ViewFrame';
import type { ShellInbox } from '../../state/inbox';
import { notifierStateCopy } from '../../state/notifierCopy';
import { InboxPanel } from './InboxPanel';

export interface InboxViewProps {
  /** Whether the window shows this view (the bell opens it; the Targets item and Ctrl+T leave). */
  readonly shown: boolean;
  /** The view's sidebar column, built by the Shell from its session. */
  readonly sidebar: ReactNode;
  /** The Shell's one Inbox owner (state/inbox.ts): consumed here, never re-read or re-listened. */
  readonly inbox: ShellInbox;
  /** Open an entry's target at the section the producer already chose (the Shell's own action). */
  readonly onOpen: (target: string, section: NavigationSection) => void;
}

/** The title bar's bell (WI-793): the owner's unread total, opening the Notifications view. An
    app overlay waits the click as the tab strip's is waited, and the bell sits inert under it. */
export function ShellInboxBell({
  count,
  inert,
  onOpen,
}: {
  readonly count: number | null;
  readonly inert: boolean;
  readonly onOpen: () => void;
}) {
  return (
    <span className="inbox-bell-slot" inert={inert || undefined}>
      <InboxBell unlocked unreadCount={count} onOpen={onOpen} />
    </span>
  );
}

export function InboxView({ shown, sidebar, inbox, onOpen }: InboxViewProps) {
  const page = useRef<HTMLDivElement>(null);
  // This effect is outside Activity: the shown guard prevents hidden-view focus, and runs
  // on each real entry. The ref is the view's own root: no global DOM selection.
  useEffect(() => {
    if (shown) page.current?.querySelector<HTMLElement>('h1[tabindex="-1"]')?.focus();
  }, [shown]);
  // The page's display clock and zone: the caller's explicit facts, read once per render.
  const nowMs = Date.now();
  const timeZone = Intl.DateTimeFormat().resolvedOptions().timeZone;
  return (
    <Activity mode={shown ? 'visible' : 'hidden'}>
      <ViewFrame>
        {sidebar}
        <main className="main">
          <div className="page" ref={page}>
            <InboxPage inbox={inbox} nowMs={nowMs} timeZone={timeZone} onOpen={onOpen} />
          </div>
        </main>
      </ViewFrame>
    </Activity>
  );
}

function InboxPage({
  inbox,
  nowMs,
  timeZone,
  onOpen,
}: {
  readonly inbox: ShellInbox;
  readonly nowMs: number;
  readonly timeZone: string;
  readonly onOpen: (target: string, section: NavigationSection) => void;
}) {
  const { list, unreadCount, busy, mark, markAllRead, retry } = inbox;
  const title = <PageHeader title="Notifications" size={22} />;
  if (list.isPending) {
    return (
      <>
        {title}
        <StatePanel title="Reading your notifications…" tone="accent" spin />
      </>
    );
  }
  if (list.isError) {
    return (
      <>
        {title}
        <StatePanel
          icon={WarningCircleIcon}
          tone="err"
          title="Notifications could not be read"
          text={uiErrorOf(list.error).message}
          actions={
            <Button variant="primary" onClick={retry}>
              Retry
            </Button>
          }
        />
      </>
    );
  }
  return (
    <InboxPanel
      unlocked
      items={list.data}
      unreadCount={unreadCount ?? 0}
      nowMs={nowMs}
      timeZone={timeZone}
      onMark={mark}
      onMarkAllRead={markAllRead}
      onOpen={onOpen}
      busy={busy}
      banner={bannerOf(inbox.notifier, retry)}
    />
  );
}

/** The notifier's own word as the banner: the accepted copy; a store refusal carries its reason.
    A refused notifier read shows the refusal's own words — never the last banner it happened to
    hold, and nothing while it is merely unknown. */
function bannerOf(notifier: ShellInbox['notifier'], retry: () => void): ReactNode | undefined {
  if (notifier.isPending) return <p>Reading notification service status…</p>;
  if (notifier.isError)
    return (
      <>
        <p>{uiErrorOf(notifier.error).message}</p>
        <Button onClick={retry}>Retry notification status</Button>
      </>
    );
  const info: NotifierInfo | undefined = notifier.data;
  if (info === undefined || info.state.status === 'running') return undefined;
  const state: NotifierInfo['state'] = info.state;
  const refusal: UiError | null = state.status === 'store_refused' ? state.reason : null;
  return (
    <>
      <p>{notifierStateCopy(state.status)}</p>
      {refusal !== null && <p>{refusal.message}</p>}
    </>
  );
}
