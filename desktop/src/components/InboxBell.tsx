// SPDX-License-Identifier: FSL-1.1-Apache-2.0
import { Badge } from './Badge';
import { IconButton } from './IconButton';
import { BellIcon } from './icons';

export interface InboxBellProps {
  /** False while the app is locked: the bell does not exist at all, never merely hidden. */
  unlocked: boolean;
  /** The unread count the caller vouches for; null when it cannot say. Never derived here. */
  unreadCount: number | null;
  /** Opening the Inbox is the only thing a click or Enter does; the bell reads, never writes. */
  onOpen: () => void;
}

/** What the button says to a reader (and as its tooltip): the count, or that there is none. */
function bellLabel(unreadCount: number | null): string {
  if (unreadCount === null) return 'Notifications, unread count unavailable';
  if (unreadCount === 0) return 'Notifications';
  return `Notifications, ${unreadCount} unread`;
}

/** The unlock-gated Inbox bell: an IconButton carrying the caller's unread count as a Badge.
    The count arrives as a prop and is announced once, by the button's accessible name; the
    visual badge (99+ at most) hangs on it muted. No store, no polling, no mark-read. */
export function InboxBell({ unlocked, unreadCount, onOpen }: InboxBellProps) {
  if (!unlocked) return null;
  return (
    <span className="inbox-bell">
      <IconButton label={bellLabel(unreadCount)} icon={BellIcon} size={34} onClick={onOpen} />
      {unreadCount !== null && (
        <span className="inbox-bell-badge" aria-hidden="true">
          <Badge count={unreadCount} tone="accent" label="unread" />
        </span>
      )}
    </span>
  );
}
