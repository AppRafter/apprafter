// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Data section's host (D.8, WI-1194): mounts one active Data sub-tab at a time
// (`Shared databases`, `Shared volumes`, `Secrets`, `Source credentials`) over the window's
// shared read foundation (`useDataSectionFacts`) so hidden sub-tabs never poll.
import { type ReactNode, useCallback, useMemo, useState } from 'react';
import { DatabaseIcon, HardDriveIcon, KeyIcon, ShieldIcon } from '../../components/icons';
import { StatePanel } from '../../components/StatePanel';
import { type TabItem, Tabs } from '../../components/Tabs';
import type { ReadTabPreviewOwner } from '../readTab/ReadTabPreview';
import { DatabasesTab } from './DatabasesTab';
import { DataPageFrame, useDataSectionFacts } from './dataReadChrome';
import { SecretsTab } from './SecretsTab';
import { VolumesTab } from './VolumesTab';

export type DataSubtab = 'databases' | 'volumes' | 'secrets' | 'creds';

export interface DataScreenHostProps {
  readonly owner: ReadTabPreviewOwner;
  readonly live: boolean;
  readonly onLiveChange: (live: boolean) => void;
  readonly onOpenTarget: () => void;
  readonly onSecurity: () => void;
  readonly blocked: boolean;
}

export function DataScreenHost({
  owner,
  live,
  onLiveChange,
  onOpenTarget,
  onSecurity,
  blocked,
}: DataScreenHostProps): ReactNode {
  const [subtab, setSubtab] = useState<DataSubtab>('databases');
  const [counts, setCounts] = useState<Partial<Record<DataSubtab, number>>>({});

  const facts = useDataSectionFacts({
    owner,
    live,
    onLiveChange,
    onOpenTarget,
    onSecurity,
    blocked,
  });

  const recordCount = useCallback((tab: DataSubtab, count: number) => {
    setCounts((prev) => (prev[tab] === count ? prev : { ...prev, [tab]: count }));
  }, []);

  const tabItems = useMemo<readonly TabItem<DataSubtab>[]>(
    () => [
      {
        id: 'databases',
        label: 'Shared databases',
        icon: DatabaseIcon,
        ...(counts.databases !== undefined ? { count: counts.databases } : {}),
      },
      {
        id: 'volumes',
        label: 'Shared volumes',
        icon: HardDriveIcon,
        ...(counts.volumes !== undefined ? { count: counts.volumes } : {}),
      },
      {
        id: 'secrets',
        label: 'Secrets',
        icon: ShieldIcon,
        ...(counts.secrets !== undefined ? { count: counts.secrets } : {}),
      },
      {
        id: 'creds',
        label: 'Source credentials',
        icon: KeyIcon,
        ...(counts.creds !== undefined ? { count: counts.creds } : {}),
      },
    ],
    [counts],
  );

  const tabsBar = (
    <Tabs value={subtab} items={tabItems} onChange={setSubtab} ariaLabel="Data resource sections" />
  );

  if (subtab === 'databases') {
    return (
      <DatabasesTab
        facts={facts}
        tabs={tabsBar}
        onCountChange={(count) => recordCount('databases', count)}
      />
    );
  }

  if (subtab === 'volumes') {
    return (
      <VolumesTab
        facts={facts}
        tabs={tabsBar}
        onCountChange={(count) => recordCount('volumes', count)}
      />
    );
  }

  if (subtab === 'secrets') {
    return (
      <SecretsTab
        facts={facts}
        tabs={tabsBar}
        onCountChange={(count) => recordCount('secrets', count)}
      />
    );
  }

  return (
    <DataPageFrame target={facts.target} controls={null} tabs={tabsBar}>
      <StatePanel
        tone="neutral"
        title="Coming in next D.8 slice"
        text="This sub-tab is wired in subsequent D.8 slices (Source credentials)."
      />
    </DataPageFrame>
  );
}
