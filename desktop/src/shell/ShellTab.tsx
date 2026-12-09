// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The tab owns its read view even on Target or a planned section. Activity stops effects
// without dropping node selection, cached inspection or the resource owner.
import { Activity, type ReactNode, useCallback, useRef, useState } from 'react';
import { ApprovalsScreenHost } from '../screens/approvals/ApprovalsScreenHost';
import { type AppNavigationTarget, AppsScreenHost } from '../screens/apps/AppsScreenHost';
import { BackupsScreenHost } from '../screens/backups/BackupsScreenHost';
import { DataScreenHost } from '../screens/data/DataScreenHost';
import { NetworkingScreenHost } from '../screens/networking/NetworkingScreenHost';
import { PlannedSection } from '../screens/placeholders/PlannedSection';
import type { ReadTabPreviewOwner } from '../screens/readTab/ReadTabPreview';
import { ReadTabView } from '../screens/readTab/ReadTabView';
import { TargetScreen } from '../screens/target/TargetScreen';
import { ScopeContext } from '../state/scope';
import type { SessionAction, TargetTab } from '../state/session';
import { TabContext } from '../state/tab';
import { tabId, tabPanelId } from './TabStrip';
import { ViewFrame } from './ViewFrame';

export function ShellTab({
  tab,
  shown,
  owner,
  sidebar,
  blocked,
  onAction,
  onSecurity,
}: {
  tab: TargetTab;
  shown: boolean;
  owner: ReadTabPreviewOwner | null;
  sidebar: ReactNode;
  blocked: boolean;
  onAction: (action: SessionAction) => void;
  onSecurity: () => void;
}) {
  const jumpNonce = useRef(0);
  const [pendingAppJump, setPendingAppJump] = useState<
    (AppNavigationTarget & { readonly nonce: number }) | null
  >(null);
  const openApp = useCallback(
    (target: AppNavigationTarget) => {
      if (owner === null || owner.scope.gone()) return;
      jumpNonce.current += 1;
      setPendingAppJump({ ...target, nonce: jumpNonce.current });
      onAction({ type: 'navigate', key: tab.key, section: 'apps' });
    },
    [onAction, owner, tab.key],
  );
  if (owner === null) return null;
  const readSection =
    tab.section === 'overview' || tab.section === 'nodes' || tab.section === 'platform'
      ? tab.section
      : null;
  const act = (action: SessionAction) => {
    if (!owner.scope.gone()) onAction(action);
  };
  return (
    <Activity mode={shown ? 'visible' : 'hidden'}>
      <ScopeContext value={owner.scope}>
        <TabContext value={{ tab, active: shown }}>
          <ViewFrame panel={{ id: tabPanelId(tab.key), labelledBy: tabId(tab.key) }}>
            {sidebar}
            <main className="main">
              <Activity mode={readSection === null ? 'hidden' : 'visible'}>
                <TabContext value={{ tab, active: shown && readSection !== null }}>
                  <ReadTabView
                    key={tab.target}
                    target={tab.target}
                    owner={owner}
                    section={readSection ?? 'overview'}
                    onSectionChange={(section) => act({ type: 'navigate', key: tab.key, section })}
                    live={tab.live ?? true}
                    onLiveChange={(live) => act({ type: 'setLive', key: tab.key, live })}
                    onOpenTargetSection={() =>
                      act({ type: 'navigate', key: tab.key, section: 'target' })
                    }
                    onSecurity={onSecurity}
                    blocked={blocked}
                  />
                </TabContext>
              </Activity>
              {tab.section === 'target' ? (
                <TargetScreen
                  name={tab.target}
                  onRenamed={(from, to) => act({ type: 'targetRenamed', from, to })}
                  onRemoved={(target) => act({ type: 'targetRemoved', target })}
                />
              ) : tab.section === 'apps' ? (
                // D.6 (WI-1054): the real Applications read, the owner's own scope, id
                // allocator and cancel path; keyed by the target, so a tab's mount never
                // answers for another target.
                <AppsScreenHost
                  key={tab.target}
                  owner={owner}
                  live={tab.live ?? true}
                  onLiveChange={(live) => act({ type: 'setLive', key: tab.key, live })}
                  onOpenTarget={() => act({ type: 'navigate', key: tab.key, section: 'target' })}
                  onSecurity={onSecurity}
                  blocked={blocked}
                  initialTarget={pendingAppJump}
                  onConsumeInitialTarget={() => setPendingAppJump(null)}
                />
              ) : tab.section === 'approvals' ? (
                // D.7 (WI-1180): the real Approvals read, the owner's own scope, id
                // allocator and cancel path; keyed by the target, so a tab's mount never
                // answers for another target — and a new mount starts at the list, so a
                // stale row's address cannot survive a target switch. Read-only: the
                // section exposes no decision control.
                <ApprovalsScreenHost
                  key={tab.target}
                  owner={owner}
                  live={tab.live ?? true}
                  onLiveChange={(live) => act({ type: 'setLive', key: tab.key, live })}
                  onOpenTarget={() => act({ type: 'navigate', key: tab.key, section: 'target' })}
                  onSecurity={onSecurity}
                  blocked={blocked}
                />
              ) : tab.section === 'data' ? (
                // D.8 (WI-1194): the real Data screen (Shared databases, Shared volumes,
                // Secrets, Source credentials), riding the owner's scope, id allocator and cancel path.
                <DataScreenHost
                  key={tab.target}
                  owner={owner}
                  live={tab.live ?? true}
                  onLiveChange={(live) => act({ type: 'setLive', key: tab.key, live })}
                  onOpenTarget={() => act({ type: 'navigate', key: tab.key, section: 'target' })}
                  onOpenApp={openApp}
                  onSecurity={onSecurity}
                  blocked={blocked}
                />
              ) : tab.section === 'network' ? (
                // D.9 (WI-1200): Networking screen (Public IP, Origin firewall, Egress profile, Domains, Certificates).
                <NetworkingScreenHost
                  key={tab.target}
                  owner={owner}
                  live={tab.live ?? true}
                  onLiveChange={(live) => act({ type: 'setLive', key: tab.key, live })}
                  onOpenTarget={() => act({ type: 'navigate', key: tab.key, section: 'target' })}
                  onSecurity={onSecurity}
                  blocked={blocked}
                />
              ) : tab.section === 'backups' ? (
                // D.11 (WI-1207): Backups, export, and restore screen.
                <BackupsScreenHost
                  key={tab.target}
                  owner={owner}
                  live={tab.live ?? true}
                  onLiveChange={(live) => act({ type: 'setLive', key: tab.key, live })}
                  onOpenTarget={() => act({ type: 'navigate', key: tab.key, section: 'target' })}
                  onSecurity={onSecurity}
                  blocked={blocked}
                />
              ) : readSection === null ? (
                <PlannedSection section={tab.section} target={tab.target} />
              ) : null}
            </main>
          </ViewFrame>
        </TabContext>
      </ScopeContext>
    </Activity>
  );
}
