// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Notifications view (WI-793): what the title bar's bell opens. This build has no live
// notification service behind it, and this page says so honestly: it reads no inbox store, no
// count, no clock, and invents none of them — no empty-list promise, no All/Unread filter, no
// mark-read, no retry, because no such operation exists here yet. The bell is the entry (the
// sidebar gains no item); the sidebar itself stays the Shell's, with the Targets and Security
// footer working as anywhere. The view keeps its place in an <Activity> like every view, so a
// hidden one keeps nothing of its own worth keeping, and wraps itself in a ViewFrame beside its
// sidebar. Shown, the focus goes to the title (a PageHeader h1 with tabindex -1), so a keyboard
// user lands on the page and normal Tab navigation continues from there. Locked, the whole
// view is gone with the shell: the gate holds neither page nor bell.
import type { ReactNode } from 'react';
import { Activity, useEffect, useRef } from 'react';
import { PageHeader } from '../../components/PageHeader';
import { StatePanel } from '../../components/StatePanel';
import { ViewFrame } from '../../shell/ViewFrame';

export interface InboxViewProps {
  /** Whether the window shows this view (the bell opens it; the Targets item and Ctrl+T leave). */
  readonly shown: boolean;
  /** The view's sidebar column, built by the Shell from its session. */
  readonly sidebar: ReactNode;
}

export function InboxView({ shown, sidebar }: InboxViewProps) {
  const page = useRef<HTMLDivElement>(null);
  // This effect is outside Activity: the shown guard prevents hidden-view focus, and runs
  // on each real entry. The ref is the view's own root: no global DOM selection.
  useEffect(() => {
    if (shown) page.current?.querySelector<HTMLElement>('h1[tabindex="-1"]')?.focus();
  }, [shown]);
  return (
    <Activity mode={shown ? 'visible' : 'hidden'}>
      <ViewFrame>
        {sidebar}
        <main className="main">
          <div className="page" ref={page}>
            <PageHeader title="Notifications" size={22} />
            <StatePanel
              title="Notification service is not connected"
              text="This build cannot read your saved inbox yet. No notification data has been loaded."
            />
          </div>
        </main>
      </ViewFrame>
    </Activity>
  );
}
