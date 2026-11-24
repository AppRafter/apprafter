// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The pure Notifications Inbox page (WI-786): the overview §4.7 screen rendered only from
// ready, genuine Rust-produced entries the caller hands in. Controlled and lock-gated — with
// `unlocked` false there is nothing here at all, not even the banner, and the page's own filter
// state dies with the lock, because the ready component below is the only hook holder. No
// store, no query, no listener, no clock: the count, the entries and `nowMs`/`timeZone` are
// the caller's vouched facts, the unread total is shown as given (never re-counted), and every
// read action is a request through a callback — nothing is marked, mutated or copied here.
// Loading, errors and transport belong to a later caller: this leaf neither invents an empty
// list nor a loading story for data it was never given. The All/Unread/target controls are
// presentation filters only — no source health, no staleness, no dedupe, no event words. A
// selected target whose entries a live refresh took away stays a visible, truthfully named
// chip, and the empty state says so and offers the one-click way back to all targets.
import type { ReactNode } from 'react';
import { useState } from 'react';
import { Button } from '../../components/Button';
import { ChipSelect } from '../../components/ChipSelect';
import { PageHeader } from '../../components/PageHeader';
import { SegmentedControl } from '../../components/SegmentedControl';
import { StatePanel } from '../../components/StatePanel';
import type { InboxId } from '../../ipc/generated/InboxId';
import type { InboxItem } from '../../ipc/generated/InboxItem';
import type { NavigationSection } from '../../ipc/generated/NavigationSection';
import { groupInboxByDay } from '../../state/inboxGroups';
import { InboxRow } from './InboxRow';

/** Which rows the person asked to see — a presentation filter, not a business verdict. */
export type InboxReadFilter = 'all' | 'unread';

export interface InboxPanelProps {
  /** False while the app is locked: the page does not exist at all, never merely hidden. */
  readonly unlocked: boolean;
  /** The ready entries, exactly as the producer appended them; nothing here rewrites one. */
  readonly items: readonly InboxItem[];
  /** The unread total the caller vouches for (the producer's metadata); shown, never re-counted. */
  readonly unreadCount: number;
  /** The page's display clock; explicit, never an ambient Date. */
  readonly nowMs: number;
  /** The zone the day groups and row times are drawn in. */
  readonly timeZone: string;
  /** Ask the caller to mark these ids read or unread; the page mutates nothing itself. */
  readonly onMark: (ids: readonly InboxId[], read: boolean) => void;
  /** Ask the caller to mark everything read; the page keeps no record of its own. */
  readonly onMarkAllRead: () => void;
  /** Open an entry's target at the section the producer already chose for it. */
  readonly onOpen: (target: string, section: NavigationSection) => void;
  /** A caller-declared pending state: the write affordances go disabled, nothing else changes. */
  readonly busy?: boolean;
  /** A slot for the caller's banner (e.g. the accepted notifier state copy); nothing by default. */
  readonly banner?: ReactNode;
}

/** The gate first: locked, the page answers nothing and mounts no ready component at all. */
export function InboxPanel(props: InboxPanelProps) {
  if (!props.unlocked) return null;
  return <InboxPanelReady {...props} />;
}

const ALL_TARGETS = ''; // The chips' first value: an empty target name filters nothing away.

/** The ready page: the only hook holder, so a lock unmounts it — and its filters — with it. */
function InboxPanelReady({
  items,
  unreadCount,
  nowMs,
  timeZone,
  onMark,
  onMarkAllRead,
  onOpen,
  busy = false,
  banner,
}: InboxPanelProps) {
  const [readFilter, setReadFilter] = useState<InboxReadFilter>('all');
  const [targetFilter, setTargetFilter] = useState(ALL_TARGETS);

  // The chips are the targets that actually appear on the rows, first-seen order, nothing else.
  const targets: string[] = [];
  for (const item of items) {
    if (!targets.includes(item.target)) targets.push(item.target);
  }
  // A live refresh can take the selected target's last entry away; the choice itself stays.
  const targetGone = targetFilter !== ALL_TARGETS && !targets.includes(targetFilter);

  // The two UI filters only narrow what is shown; counts and props stay exactly as they came.
  const visible = items.filter(
    (item) =>
      (readFilter === 'all' || !item.read) &&
      (targetFilter === ALL_TARGETS || item.target === targetFilter),
  );
  const days = groupInboxByDay(visible, nowMs, timeZone);

  // An empty list says why: a target the refresh emptied offers the way back to all targets; a
  // target whose every entry is read says so; only a truly empty inbox says "Nothing here.".
  const emptyPanel = targetGone ? (
    <StatePanel
      title={`No notifications for ${targetFilter}.`}
      actions={
        <Button size={28} onClick={() => setTargetFilter(ALL_TARGETS)}>
          Show all targets
        </Button>
      }
    />
  ) : readFilter === 'unread' && items.length > 0 ? (
    <StatePanel
      title={
        targetFilter === ALL_TARGETS
          ? 'No unread notifications.'
          : `No unread notifications for ${targetFilter}.`
      }
    />
  ) : (
    <StatePanel title="Nothing here." />
  );

  return (
    <section className="inbox-panel">
      <PageHeader
        title="Notifications"
        sub="Everything AppRafter has told you about the targets it checks."
        actions={
          <Button size={28} disabled={busy || unreadCount === 0} onClick={onMarkAllRead}>
            Mark all read
          </Button>
        }
      />
      {banner !== undefined && <div className="inbox-panel-banner">{banner}</div>}
      <div className="inbox-panel-toolbar">
        <SegmentedControl<InboxReadFilter>
          ariaLabel="Show"
          value={readFilter}
          options={[
            { value: 'all', label: 'All' },
            { value: 'unread', label: `Unread (${unreadCount})` },
          ]}
          onChange={setReadFilter}
        />
        <ChipSelect<string>
          legend="Target"
          value={targetFilter}
          options={[
            { value: ALL_TARGETS, label: 'All targets' },
            ...targets.map((target) => ({ value: target, label: target })),
            // The selected chip never disappears mid-session: an emptied target stays on,
            // labeled by what is true about it now.
            ...(targetGone ? [{ value: targetFilter, label: `${targetFilter} (no entries)` }] : []),
          ]}
          onChange={setTargetFilter}
        />
      </div>
      {days.length === 0
        ? emptyPanel
        : days.map((day) => (
            <section className="inbox-day" key={day.key}>
              <h2 className="inbox-day-label">{day.label}</h2>
              <div className="inbox-rows">
                {day.items.map((item) => (
                  <InboxRow
                    key={item.id}
                    item={item}
                    timeZone={timeZone}
                    busy={busy}
                    onOpen={onOpen}
                    onMark={onMark}
                  />
                ))}
              </div>
            </section>
          ))}
    </section>
  );
}
