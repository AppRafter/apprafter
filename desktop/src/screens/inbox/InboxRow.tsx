// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// One Inbox row (WI-786): the row's main content is itself the open control — a real native
// button (type button) spanning the unread dot, the kind icon and the Rust-produced words with
// their target and clock time, named 'Open <title>' so every row is distinguishable to a
// reader and to the keyboard. The read request is a sibling button beside it, never nested
// inside it, so marking read can never also open. Producer gap facts are closed and read-only
// by definition, so a gap row gets no read toggle at all. The words present exactly as
// produced; the write is a request through `onMark`, and nothing in the entry is rewritten,
// re-classified or optimistically mutated here.
import { Button } from '../../components/Button';
import type { Icon } from '../../components/icons';
import {
  ArrowsClockwiseIcon,
  CheckCircleIcon,
  DatabaseIcon,
  EyeSlashIcon,
  GlobeSimpleIcon,
  HardDriveIcon,
  PlugIcon,
  SealCheckIcon,
  ShieldIcon,
  StackIcon,
  WarningCircleIcon,
  WarningOctagonIcon,
} from '../../components/icons';
import { Tag } from '../../components/Tag';
import type { InboxId } from '../../ipc/generated/InboxId';
import type { InboxItem } from '../../ipc/generated/InboxItem';
import type { InboxKind } from '../../ipc/generated/InboxKind';
import type { NavigationSection } from '../../ipc/generated/NavigationSection';
import { formatInboxTime } from '../../state/inboxGroups';

/** Which icon stands for a kind — presentation only, one for each of the thirteen, nothing more. */
const KIND_ICONS: Record<InboxKind, Icon> = {
  approval: SealCheckIcon,
  back_online: GlobeSimpleIcon,
  backup: DatabaseIcon,
  backup_failed: WarningOctagonIcon,
  degraded: WarningCircleIcon,
  gap: EyeSlashIcon,
  integrity_failed: ShieldIcon,
  offline: PlugIcon,
  platform: StackIcon,
  pressure: HardDriveIcon,
  recovered: CheckCircleIcon,
  update: ArrowsClockwiseIcon,
  warn: WarningCircleIcon,
};

export interface InboxRowProps {
  readonly item: InboxItem;
  /** The zone the entry's clock time is drawn in, the caller's own. */
  readonly timeZone: string;
  /** A caller-declared pending state: the row's write affordance goes disabled. */
  readonly busy: boolean;
  readonly onOpen: (target: string, section: NavigationSection) => void;
  readonly onMark: (ids: readonly InboxId[], read: boolean) => void;
}

export function InboxRow({ item, timeZone, busy, onOpen, onMark }: InboxRowProps) {
  const KindIcon = KIND_ICONS[item.kind];
  const requestRead = !item.read;
  return (
    <div
      className="inbox-row"
      data-id={item.id}
      data-kind={item.kind}
      data-read={item.read || undefined}
      data-target={item.target}
    >
      <button
        type="button"
        className="inbox-row-main"
        aria-label={`Open ${item.title}`}
        onClick={() => onOpen(item.target, item.section)}
      >
        <span className="inbox-row-dot" data-unread={!item.read || undefined} aria-hidden="true" />
        <span className="inbox-row-icon" aria-hidden="true">
          <KindIcon />
        </span>
        <span className="inbox-row-text">
          <span className="inbox-row-title">{item.title}</span>
          {item.body !== '' && <span className="inbox-row-body">{item.body}</span>}
          <span className="inbox-row-meta">
            <Tag variant="chip" mono>
              {item.target}
            </Tag>
            <span className="inbox-row-time">{formatInboxTime(item.at, timeZone)}</span>
          </span>
        </span>
      </button>
      {item.kind !== 'gap' && (
        <Button
          size={26}
          variant="ghost"
          disabled={busy}
          onClick={() => onMark([item.id], requestRead)}
        >
          {requestRead ? 'Mark as read' : 'Mark as unread'}
        </Button>
      )}
    </div>
  );
}
