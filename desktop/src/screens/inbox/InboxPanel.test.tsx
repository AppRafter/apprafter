// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The pure Notifications Inbox page (WI-786) over the accepted genuine Rust fixture pack: every
// row, word, count and instant here comes from NOTIFIER_INBOX_FIXTURES — nothing invented, no
// gap-reason formatter, no store. All clocks are explicit, and the page only ever asks through
// callbacks: the caller's props must survive every interaction byte for byte.
import { describe, expect, mock, test } from 'bun:test';
import { render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { NOTIFIER_INBOX_FIXTURES } from '../../ipc/mock/notifier-inbox-fixtures';
import { notifierStateCopy } from '../../state/notifierCopy';
import { InboxPanel } from './InboxPanel';

const pack = NOTIFIER_INBOX_FIXTURES;

type PanelProps = Parameters<typeof InboxPanel>[0];

const props = (over: Partial<PanelProps> = {}): PanelProps => ({
  unlocked: true,
  items: pack.items,
  unreadCount: pack.unreadCount,
  nowMs: pack.now,
  timeZone: 'UTC',
  onMark: mock(() => {}),
  onMarkAllRead: mock(() => {}),
  onOpen: mock(() => {}),
  ...over,
});

const rows = () => Array.from(document.querySelectorAll<HTMLElement>('.inbox-row'));

const rowById = (id: string): HTMLElement => {
  const row = document.querySelector<HTMLElement>(`.inbox-row[data-id="${id}"]`);
  if (row === null) throw new Error(`no row for ${id}`);
  return row;
};

const dayOf = (label: string): HTMLElement | undefined =>
  Array.from(document.querySelectorAll<HTMLElement>('.inbox-day')).find(
    (day) => day.querySelector('.inbox-day-label')?.textContent === label,
  );

const buttonOf = (name: string): HTMLButtonElement =>
  screen.getByRole('button', { name }) as HTMLButtonElement;

describe('InboxPanel', () => {
  test('locked: nothing at all — no page, no banner, no words', () => {
    const { container } = render(
      <InboxPanel {...props({ unlocked: false, banner: <p>hidden words</p> })} />,
    );
    expect(container.innerHTML).toBe('');
  });

  test('locking mid-session unmounts everything, and an unlock starts from the default filters', async () => {
    const user = userEvent.setup();
    const view = render(<InboxPanel {...props()} />);
    await user.click(screen.getByRole('radio', { name: 'Unread (10)' }));
    await user.click(screen.getByRole('radio', { name: 'fixture-stage' }));
    expect(rows().length).toBe(2);
    view.rerender(<InboxPanel {...props({ unlocked: false })} />);
    expect(view.container.innerHTML).toBe('');
    view.rerender(<InboxPanel {...props()} />);
    expect(rows().length).toBe(19);
    expect(screen.getByRole('radio', { name: 'All' }).getAttribute('aria-checked')).toBe('true');
    expect((screen.getByRole('radio', { name: 'All targets' }) as HTMLInputElement).checked).toBe(
      true,
    );
  });

  test('the page is titled Notifications, with its subtext and a Mark all read button', () => {
    render(<InboxPanel {...props()} />);
    expect(screen.getByRole('heading', { level: 1, name: 'Notifications' })).toBeDefined();
    expect(
      screen.getByText('Everything AppRafter has told you about the targets it checks.'),
    ).toBeDefined();
    expect(buttonOf('Mark all read')).toBeDefined();
  });

  test('every accepted row renders: 19 rows, all 13 kinds, 10 unread dots', () => {
    render(<InboxPanel {...props()} />);
    expect(rows().length).toBe(19);
    const kinds = [
      'approval',
      'degraded',
      'recovered',
      'platform',
      'pressure',
      'update',
      'backup',
      'backup_failed',
      'integrity_failed',
      'warn',
      'offline',
      'back_online',
      'gap',
    ];
    expect(kinds.every((kind) => rows().some((row) => row.dataset.kind === kind))).toBe(true);
    expect(
      rows().filter((row) => row.querySelector('.inbox-row-dot')?.hasAttribute('data-unread'))
        .length,
    ).toBe(10);
  });

  test('the Rust words survive byte for byte, including the found-after lines and the 1970 gap', () => {
    render(<InboxPanel {...props()} />);
    const afterGapIds = [
      'fixture-inbox-016',
      'fixture-inbox-017',
      'fixture-inbox-018',
      'fixture-inbox-019',
    ];
    expect(afterGapIds.length).toBe(4);
    for (const id of afterGapIds) {
      const body = rowById(id).querySelector('.inbox-row-body')?.textContent;
      expect(body).toBe(pack.items.find((item) => item.id === id)?.body);
    }
    expect(rowById('fixture-inbox-016').querySelector('.inbox-row-body')?.textContent).toContain(
      'found after AppRafter was locked',
    );
    expect(rowById('fixture-inbox-015').querySelector('.inbox-row-title')?.textContent).toContain(
      '1970-01-01 00:06 UTC to 1970-01-01 00:09 UTC',
    );
    expect(rowById('fixture-inbox-015').textContent).not.toContain('2026');
    expect(rowById('fixture-inbox-001').querySelector('.inbox-row-time')?.textContent).toBe(
      '11:45',
    );
  });

  test('day groups: Today 6, Yesterday 4, and the two older dates 3 and 6', () => {
    render(<InboxPanel {...props()} />);
    expect(dayOf('Today')?.querySelectorAll('.inbox-row').length).toBe(6);
    expect(dayOf('Yesterday')?.querySelectorAll('.inbox-row').length).toBe(4);
    expect(dayOf('20 Oct 2026')?.querySelectorAll('.inbox-row').length).toBe(3);
    expect(dayOf('16 Oct 2026')?.querySelectorAll('.inbox-row').length).toBe(6);
  });

  test('Unread shows exactly the ten unread rows; a target chip narrows within it', async () => {
    const user = userEvent.setup();
    render(<InboxPanel {...props()} />);
    await user.click(screen.getByRole('radio', { name: 'Unread (10)' }));
    expect(rows().length).toBe(10);
    expect(rows().every((row) => row.dataset.read === undefined)).toBe(true);
    await user.click(screen.getByRole('radio', { name: 'fixture-stage' }));
    expect(rows().length).toBe(2);
    expect(rows().every((row) => row.dataset.target === 'fixture-stage')).toBe(true);
    // The counts stay the caller's: a narrowed list, the same authoritative ten, mark-all open.
    expect(screen.getByRole('radio', { name: 'Unread (10)' })).toBeDefined();
    expect(buttonOf('Mark all read').disabled).toBe(false);
    await user.click(screen.getByRole('radio', { name: 'All' }));
    await user.click(screen.getByRole('radio', { name: 'All targets' }));
    expect(rows().length).toBe(19);
  });

  test('opening a row asks for exactly the target and section Rust already chose', async () => {
    const user = userEvent.setup();
    const onOpen = mock(() => {});
    render(<InboxPanel {...props({ onOpen })} />);
    await user.click(
      within(rowById('fixture-inbox-001')).getByRole('button', {
        name: 'Open Approval needed on fixture-prod',
      }),
    );
    expect(onOpen).toHaveBeenCalledWith('fixture-prod', 'approvals');
    await user.click(
      within(rowById('fixture-inbox-019')).getByRole('button', {
        name: 'Open fixture-prod: Synced is not healthy',
      }),
    );
    expect(onOpen).toHaveBeenCalledWith('fixture-prod', 'platform');
  });

  test('the row title itself opens once: a click and an Enter both do, and marking never opens', async () => {
    const user = userEvent.setup();
    const onOpen = mock(() => {});
    const onMark = mock(() => {});
    render(<InboxPanel {...props({ onOpen, onMark })} />);
    const main = within(rowById('fixture-inbox-002')).getByRole('button', {
      name: 'Open shop/shop-1 reports a problem on fixture-prod',
    });
    expect((main as HTMLButtonElement).disabled).toBe(false);
    await user.click(main);
    expect(onOpen).toHaveBeenCalledTimes(1);
    expect(onOpen).toHaveBeenCalledWith('fixture-prod', 'apps');
    // The main control is a real button: the keyboard opens through it too, once.
    await user.keyboard('{Enter}');
    expect(onOpen).toHaveBeenCalledTimes(2);
    expect(onOpen).toHaveBeenLastCalledWith('fixture-prod', 'apps');
    // The read control stays a sibling button: it acts alone and never opens.
    await user.click(
      within(rowById('fixture-inbox-002')).getByRole('button', { name: 'Mark as read' }),
    );
    expect(onMark).toHaveBeenCalledTimes(1);
    expect(onMark).toHaveBeenCalledWith(['fixture-inbox-002'], true);
    expect(onOpen).toHaveBeenCalledTimes(2);
  });

  test('a row asks for the opposite of its own read state, and marking never navigates', async () => {
    const user = userEvent.setup();
    const onMark = mock(() => {});
    const onOpen = mock(() => {});
    render(<InboxPanel {...props({ onMark, onOpen })} />);
    await user.click(
      within(rowById('fixture-inbox-001')).getByRole('button', { name: 'Mark as read' }),
    );
    expect(onMark).toHaveBeenCalledTimes(1);
    expect(onMark).toHaveBeenCalledWith(['fixture-inbox-001'], true);
    await user.click(
      within(rowById('fixture-inbox-011')).getByRole('button', { name: 'Mark as unread' }),
    );
    expect(onMark).toHaveBeenCalledTimes(2);
    expect(onMark).toHaveBeenCalledWith(['fixture-inbox-011'], false);
    expect(onOpen).not.toHaveBeenCalled();
  });

  test('a gap row opens like any row and has no unread-making action at all', () => {
    render(<InboxPanel {...props()} />);
    const row = rowById('fixture-inbox-015');
    expect(
      within(row).getByRole('button', {
        name: 'Open Not checked from 1970-01-01 00:06 UTC to 1970-01-01 00:09 UTC — AppRafter was locked',
      }),
    ).toBeDefined();
    expect(within(row).queryByRole('button', { name: 'Mark as unread' })).toBeNull();
    expect(within(row).queryByRole('button', { name: 'Mark as read' })).toBeNull();
  });

  test('Mark all read asks once through its callback, not through the rows', async () => {
    const user = userEvent.setup();
    const onMarkAllRead = mock(() => {});
    const onMark = mock(() => {});
    render(<InboxPanel {...props({ onMarkAllRead, onMark })} />);
    await user.click(buttonOf('Mark all read'));
    expect(onMarkAllRead).toHaveBeenCalledTimes(1);
    expect(onMark).not.toHaveBeenCalled();
  });

  test('the caller says zero unread: Mark all read is disabled and the empty list is said', () => {
    render(<InboxPanel {...props({ items: [], unreadCount: 0 })} />);
    expect(buttonOf('Mark all read').disabled).toBe(true);
    expect(screen.getByRole('heading', { name: 'Nothing here.' })).toBeDefined();
    expect(document.querySelectorAll('.inbox-day').length).toBe(0);
  });

  test('an all-read inbox is distinct from an empty inbox under the Unread filter', async () => {
    const user = userEvent.setup();
    render(
      <InboxPanel {...props({ items: pack.items.filter((item) => item.read), unreadCount: 0 })} />,
    );
    await user.click(screen.getByRole('radio', { name: 'Unread (0)' }));
    expect(rows().length).toBe(0);
    expect(screen.getByRole('heading', { name: 'No unread notifications.' })).toBeDefined();
  });

  test('a live refresh that empties the selected target keeps the chip, explains the gap, and one click shows the rest', async () => {
    const user = userEvent.setup();
    const view = render(<InboxPanel {...props()} />);
    await user.click(screen.getByRole('radio', { name: 'fixture-stage' }));
    expect(rows().length).toBe(2);
    // A live readback takes both fixture-stage entries away; fixture-prod stays, 8 unread.
    const stageGone = pack.items.filter((item) => item.target !== 'fixture-stage');
    view.rerender(<InboxPanel {...props({ items: stageGone, unreadCount: 8 })} />);
    // The selection survives visibly: the chip stays, truthfully named and still checked.
    const chip = screen.getByRole('radio', {
      name: 'fixture-stage (no entries)',
    }) as HTMLInputElement;
    expect(chip.checked).toBe(true);
    // Counts and mark actions stay the caller's global facts, not a recount.
    expect(screen.getByRole('radio', { name: 'Unread (8)' })).toBeDefined();
    expect(buttonOf('Mark all read').disabled).toBe(false);
    // The empty state names the vanished target and offers the one-click way back.
    expect(
      screen.getByRole('heading', { name: 'No notifications for fixture-stage.' }),
    ).toBeDefined();
    await user.click(buttonOf('Show all targets'));
    expect(rows().length).toBe(17);
    expect((screen.getByRole('radio', { name: 'All targets' }) as HTMLInputElement).checked).toBe(
      true,
    );
    // A living target whose every entry is read says so under Unread — not "Nothing here.".
    const stageRead: PanelProps['items'] = [
      ...stageGone,
      ...pack.items
        .filter((item) => item.target === 'fixture-stage')
        .map((item) => ({ ...item, read: true })),
    ];
    view.rerender(<InboxPanel {...props({ items: stageRead, unreadCount: 8 })} />);
    await user.click(screen.getByRole('radio', { name: 'Unread (8)' }));
    expect(rows().length).toBe(8);
    await user.click(screen.getByRole('radio', { name: 'fixture-stage' }));
    expect(rows().length).toBe(0);
    expect(
      screen.getByRole('heading', { name: 'No unread notifications for fixture-stage.' }),
    ).toBeDefined();
    expect(screen.queryByRole('button', { name: 'Show all targets' })).toBeNull();
  });

  test('the banner slot carries the caller’s node — the accepted notifier copy, not new words', () => {
    render(
      <InboxPanel
        {...props({
          banner: (
            <>
              <p>{notifierStateCopy('second_instance')}</p>
              <p>{notifierStateCopy('settings_unreadable')}</p>
            </>
          ),
        })}
      />,
    );
    expect(screen.getByText(notifierStateCopy('second_instance'))).toBeDefined();
    expect(screen.getByText(notifierStateCopy('settings_unreadable'))).toBeDefined();
  });

  test('without a banner there is none — the slot invents nothing', () => {
    render(<InboxPanel {...props()} />);
    expect(screen.queryByText(notifierStateCopy('second_instance'))).toBeNull();
  });

  test('busy: the pending affordances are disabled — every row write and Mark all read', () => {
    render(<InboxPanel {...props({ busy: true })} />);
    expect(buttonOf('Mark all read').disabled).toBe(true);
    const unreadRows = rows().filter((row) => row.dataset.read === undefined);
    expect(unreadRows.length).toBe(10);
    expect(
      unreadRows.every(
        (row) =>
          (within(row).getByRole('button', { name: 'Mark as read' }) as HTMLButtonElement).disabled,
      ),
    ).toBe(true);
    expect(
      (
        within(rowById('fixture-inbox-011')).getByRole('button', {
          name: 'Mark as unread',
        }) as HTMLButtonElement
      ).disabled,
    ).toBe(true);
    // Opening is a read, not a write: the main control stays available and enabled.
    const main = within(rowById('fixture-inbox-001')).getByRole('button', {
      name: 'Open Approval needed on fixture-prod',
    });
    expect((main as HTMLButtonElement).disabled).toBe(false);
  });

  test('a long target wraps inside its chip: the wrap rules are scoped to inbox rows', async () => {
    const style = document.createElement('style');
    style.textContent = await Bun.file(new URL('../../styles/inbox.css', import.meta.url)).text();
    document.head.append(style);
    try {
      render(<InboxPanel {...props()} />);
      const tag = rowById('fixture-inbox-001').querySelector('.inbox-row-meta .tag');
      if (tag === null) throw new Error('the row target chip must be present');
      const rule = Array.from(style.sheet?.cssRules ?? [])
        .map((entry) => entry.cssText)
        .find((css) => css.startsWith('.inbox-row-meta .tag'));
      expect(rule).toBeDefined();
      expect(rule?.includes('white-space')).toBe(true);
      expect(rule?.includes('normal')).toBe(true);
      expect(rule?.includes('overflow-wrap')).toBe(true);
      expect(rule?.includes('anywhere')).toBe(true);
      expect(getComputedStyle(tag).overflowWrap).toBe('anywhere');
    } finally {
      style.remove();
    }
  });

  test('the page only asks: the caller’s props survive every interaction untouched', async () => {
    const user = userEvent.setup();
    const onMark = mock(() => {});
    const snapshot = structuredClone(pack.items);
    render(<InboxPanel {...props({ onMark })} />);
    await user.click(
      within(rowById('fixture-inbox-001')).getByRole('button', { name: 'Mark as read' }),
    );
    await user.click(screen.getByRole('radio', { name: 'Unread (10)' }));
    await user.click(screen.getByRole('radio', { name: 'fixture-stage' }));
    await user.click(buttonOf('Mark all read'));
    expect(onMark).toHaveBeenCalledTimes(1);
    expect(pack.items).toEqual(snapshot);
    expect(pack.unreadCount).toBe(10);
    expect(pack.now).toBe(1793707200000);
  });
});
