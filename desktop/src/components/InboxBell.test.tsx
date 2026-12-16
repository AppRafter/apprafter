// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The bell is a pure widget: every number here is a scalar the test hands it, not a record from
// the inbox store — that wiring is elsewhere, and this file imports nothing but the component.
import { describe, expect, mock, test } from 'bun:test';
import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { InboxBell } from './InboxBell';

describe('InboxBell', () => {
  test('locked: nothing at all — no button, no title, no count, whatever the count is', () => {
    const { container } = render(<InboxBell unlocked={false} unreadCount={7} onOpen={mock()} />);
    expect(container.innerHTML).toBe('');
    const { container: none } = render(
      <InboxBell unlocked={false} unreadCount={null} onOpen={mock()} />,
    );
    expect(none.innerHTML).toBe('');
  });

  test('unlocked at zero: the bell alone, no badge', () => {
    render(<InboxBell unlocked unreadCount={0} onOpen={mock()} />);
    expect(screen.getByRole('button', { name: 'Notifications' })).toBeDefined();
    expect(document.querySelector('.badge')).toBeNull();
  });

  test('unlocked with a known count: the accent badge hangs on the bell, a click opens once', async () => {
    const onOpen = mock();
    render(<InboxBell unlocked unreadCount={3} onOpen={onOpen} />);
    const button = screen.getByRole('button', { name: 'Notifications, 3 unread' });
    expect(button.dataset.size).toBe('34');
    expect(button.querySelector('svg')?.getAttribute('aria-hidden')).toBe('true');
    const badge = document.querySelector('.badge') as HTMLElement;
    expect(badge.dataset.tone).toBe('accent');
    expect(screen.getByText('3').getAttribute('aria-hidden')).toBe('true');
    // And the whole badge is inside the muted wrapper: its sentence never reaches the reader —
    // the button's accessible name is the only voice.
    expect(document.querySelector('.inbox-bell-badge')?.getAttribute('aria-hidden')).toBe('true');
    await userEvent.setup().click(button);
    expect(onOpen).toHaveBeenCalledTimes(1);
  });

  test('the decorative badge leaves pointer events to the button underneath', async () => {
    const style = document.createElement('style');
    style.textContent = await Bun.file(new URL('../styles/inbox.css', import.meta.url)).text();
    document.head.append(style);
    try {
      render(<InboxBell unlocked unreadCount={3} onOpen={mock()} />);
      const badge = document.querySelector('.inbox-bell .badge');
      if (!badge) throw new Error('The badge must be present');
      expect(getComputedStyle(badge).pointerEvents).toBe('none');
    } finally {
      style.remove();
    }
  });

  test('over 99: the badge caps at 99+, the accessible name keeps the real count, said once', () => {
    render(<InboxBell unlocked unreadCount={120} onOpen={mock()} />);
    expect(screen.getByText('99+')).toBeDefined();
    expect(screen.getByRole('button', { name: 'Notifications, 120 unread' })).toBeDefined();
    // The badge wrapper is aria-hidden, so the sentence inside it never reaches the reader a
    // second time: the count is announced by the button's name alone.
    expect(document.querySelector('.inbox-bell-badge')?.getAttribute('aria-hidden')).toBe('true');
  });

  test('null count: unavailable is said, no zero is invented, and the bell still opens', async () => {
    const onOpen = mock();
    render(<InboxBell unlocked unreadCount={null} onOpen={onOpen} />);
    const button = screen.getByRole('button', {
      name: 'Notifications, unread count unavailable',
    });
    expect(document.querySelector('.badge')).toBeNull();
    expect(screen.queryByText('0')).toBeNull();
    await userEvent.setup().click(button);
    expect(onOpen).toHaveBeenCalledTimes(1);
  });

  test('the keyboard opens it too: focus it, press Enter, it opens once', async () => {
    const onOpen = mock();
    render(<InboxBell unlocked unreadCount={3} onOpen={onOpen} />);
    screen.getByRole('button', { name: 'Notifications, 3 unread' }).focus();
    await userEvent.keyboard('{Enter}');
    expect(onOpen).toHaveBeenCalledTimes(1);
  });

  test('the count is the caller’s: opening it changes nothing the bell shows', async () => {
    const onOpen = mock();
    const { rerender } = render(<InboxBell unlocked unreadCount={3} onOpen={onOpen} />);
    const before = document.querySelector('.inbox-bell')?.innerHTML;
    await userEvent.setup().click(screen.getByRole('button', { name: 'Notifications, 3 unread' }));
    expect(onOpen).toHaveBeenCalledTimes(1);
    rerender(<InboxBell unlocked unreadCount={3} onOpen={onOpen} />);
    expect(document.querySelector('.inbox-bell')?.innerHTML).toBe(before);
  });
});
