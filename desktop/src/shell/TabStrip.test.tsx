// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The strip's pulse facts (WI-839): a delivered TargetPulse lights the tab by its target NAME,
// never the tab key; missing, unknown-count, zero, off and a running operation each keep their
// own honest display. The tab's accessible name stays the target's name, while the computed
// accessible description carries the projected pulse, the exact approval count or reason, and
// the native last check — asserted through role options, not hidden-DOM presence.
import { describe, expect, mock, test } from 'bun:test';
import { cleanup, render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import type { TargetPulse } from '../ipc/generated/TargetPulse';
import type { TargetTab, View } from '../state/session';
import { TabStrip, type TabStripProps, tabDescId, tabId, tabPanelId } from './TabStrip';

const TABS: TargetTab[] = [
  { key: 'a', target: 'prod-eu', section: 'overview' },
  { key: 'b', target: 'staging', section: 'apps' },
];

/** A never-read pulse as the native mock builds one, with every fact the test overrides. */
const pulse = (over: Partial<TargetPulse> = {}): TargetPulse => ({
  target: 'prod-eu',
  health: 'unknown',
  approvals: null,
  approvalsUnknownReason: null,
  reach: null,
  platformVersion: null,
  checkedAt: null,
  lastContact: null,
  nextCheck: null,
  enabled: true,
  ...over,
});

function strip(view: View, more: Partial<TabStripProps> = {}) {
  const onShow = mock();
  const onClose = mock();
  const onNewTab = mock();
  const props: TabStripProps = {
    tabs: TABS,
    view,
    os: 'windows',
    running: new Set<string>(),
    onShow,
    onClose,
    onNewTab,
    ...more,
  };
  render(<TabStrip {...props} />);
  return { user: userEvent.setup(), onShow, onClose, onNewTab };
}

/** A strip whose tabs and view the test changes afterwards, as the shell's reducer would. */
function closable(view: View) {
  const onClose = mock();
  const props = (tabs: readonly TargetTab[], shown: View): TabStripProps => ({
    tabs,
    view: shown,
    os: 'windows',
    running: new Set<string>(),
    onShow: mock(),
    onClose,
    onNewTab: mock(),
  });
  const { rerender } = render(<TabStrip {...props(TABS, view)} />);
  return {
    user: userEvent.setup(),
    onClose,
    rerender: (tabs: readonly TargetTab[], shown: View) =>
      rerender(<TabStrip {...props(tabs, shown)} />),
  };
}

describe('TabStrip', () => {
  test('one tab per open target; the shown one is selected', () => {
    strip({ kind: 'tab', key: 'b' });
    const tabs = within(screen.getByRole('tablist')).getAllByRole('tab');
    expect(tabs.map((t) => t.querySelector('.tab-name')?.textContent)).toEqual([
      'prod-eu',
      'staging',
    ]);
    expect(tabs.map((t) => t.getAttribute('aria-selected'))).toEqual(['false', 'true']);
  });

  test('a click shows a tab; its close button closes it without showing it', async () => {
    const { user, onShow, onClose } = strip({ kind: 'tab', key: 'b' });
    await user.click(screen.getByRole('tab', { name: 'prod-eu' }));
    expect(onShow).toHaveBeenCalledWith({ kind: 'tab', key: 'a' });
    onShow.mockClear();
    await user.click(screen.getByRole('button', { name: 'Close prod-eu' }));
    expect(onClose).toHaveBeenCalledWith('a');
    expect(onShow).not.toHaveBeenCalled();
  });

  test('+ opens the Targets view, says its shortcut, and is pressed while that view shows', async () => {
    const { user, onNewTab } = strip({ kind: 'targets' }, { os: 'macos' });
    const plus = screen.getByRole('button', { name: 'Open a cluster' });
    expect(plus.getAttribute('title')).toBe('Open a cluster (⌘T)');
    expect(plus.getAttribute('aria-pressed')).toBe('true');
    expect(
      within(screen.getByRole('tablist'))
        .getAllByRole('tab')
        .map((t) => t.getAttribute('aria-selected')),
    ).toEqual(['false', 'false']);
    await user.click(plus);
    expect(onNewTab).toHaveBeenCalledTimes(1);
  });

  test('a tab shows unavailable status, and ? for the count the Shell cannot say yet', () => {
    strip({ kind: 'tab', key: 'a' });
    const tab = screen.getByRole('tab', { name: 'prod-eu' });
    expect(tab.querySelector('.dot')?.getAttribute('data-tone')).toBe('unknown');
    expect(tab.querySelector('.badge')?.textContent).toContain('?');
  });

  test('each tab has an id and controls its panel', () => {
    strip({ kind: 'tab', key: 'a' });
    const tab = screen.getByRole('tab', { name: 'prod-eu' });
    expect(tab.id).toBe(tabId('a'));
    expect(tab.getAttribute('aria-controls')).toBe(tabPanelId('a'));
  });

  test('one tab stop: the shown tab, or the first while the Targets view shows', () => {
    strip({ kind: 'tab', key: 'b' });
    const stops = () =>
      within(screen.getByRole('tablist'))
        .getAllByRole('tab')
        .map((t) => t.tabIndex);
    expect(stops()).toEqual([-1, 0]);
    cleanup();
    strip({ kind: 'targets' });
    expect(stops()).toEqual([0, -1]);
  });

  test('the arrow keys, Home and End move to a tab and show it, wrapping at the ends', async () => {
    const { user, onShow } = strip({ kind: 'tab', key: 'a' });
    screen.getByRole('tab', { name: 'prod-eu' }).focus();
    await user.keyboard('{ArrowRight}');
    expect(document.activeElement).toBe(screen.getByRole('tab', { name: 'staging' }));
    expect(onShow).toHaveBeenLastCalledWith({ kind: 'tab', key: 'b' });
    await user.keyboard('{ArrowRight}');
    expect(document.activeElement).toBe(screen.getByRole('tab', { name: 'prod-eu' }));
    expect(onShow).toHaveBeenLastCalledWith({ kind: 'tab', key: 'a' });
    await user.keyboard('{ArrowLeft}');
    expect(onShow).toHaveBeenLastCalledWith({ kind: 'tab', key: 'b' });
    await user.keyboard('{Home}');
    expect(onShow).toHaveBeenLastCalledWith({ kind: 'tab', key: 'a' });
    await user.keyboard('{End}');
    expect(document.activeElement).toBe(screen.getByRole('tab', { name: 'staging' }));
    expect(onShow).toHaveBeenLastCalledWith({ kind: 'tab', key: 'b' });
  });

  test('the close buttons are not Tab stops: the strip stays one stop, as the tabs pattern has it', () => {
    strip({ kind: 'tab', key: 'a' });
    for (const name of ['Close prod-eu', 'Close staging']) {
      expect(screen.getByRole('button', { name }).tabIndex).toBe(-1);
    }
  });

  test('Delete closes the focused tab, and the focus moves to the tab that follows it', async () => {
    const view: View = { kind: 'tab', key: 'a' };
    const { user, onClose, rerender } = closable(view);
    screen.getByRole('tab', { name: 'prod-eu' }).focus();
    await user.keyboard('{Delete}');
    expect(onClose).toHaveBeenCalledWith('a');
    // The parent drops the tab and shows its neighbour (sessionReducer's closeTab).
    rerender([TABS[1] as TargetTab], { kind: 'tab', key: 'b' });
    expect(document.activeElement).toBe(screen.getByRole('tab', { name: 'staging' }));
  });

  test('…the last tab hands the focus back to the one before it, and the only one to +', async () => {
    const { user, onClose, rerender } = closable({ kind: 'tab', key: 'b' });
    screen.getByRole('tab', { name: 'staging' }).focus();
    await user.keyboard('{Delete}');
    expect(onClose).toHaveBeenCalledWith('b');
    rerender([TABS[0] as TargetTab], { kind: 'tab', key: 'a' });
    expect(document.activeElement).toBe(screen.getByRole('tab', { name: 'prod-eu' }));
    await user.keyboard('{Delete}');
    expect(onClose).toHaveBeenLastCalledWith('a');
    rerender([], { kind: 'targets' });
    expect(document.activeElement).toBe(screen.getByRole('button', { name: 'Open a cluster' }));
  });

  test('other keys on a tab close nothing', async () => {
    const { user, onClose } = strip({ kind: 'tab', key: 'a' });
    screen.getByRole('tab', { name: 'prod-eu' }).focus();
    await user.keyboard('{Backspace}{Enter}x');
    expect(onClose).not.toHaveBeenCalled();
  });

  test('the shown tab is scrolled into view, so one past the window width is reachable', () => {
    const scrolled: Element[] = [];
    const original = HTMLElement.prototype.scrollIntoView;
    HTMLElement.prototype.scrollIntoView = function (this: HTMLElement) {
      scrolled.push(this);
    };
    try {
      strip({ kind: 'tab', key: 'b' });
      expect(scrolled).toContain(screen.getByRole('tab', { name: 'staging' }));
    } finally {
      HTMLElement.prototype.scrollIntoView = original;
    }
  });

  test('a spinner replaces the dot while an operation runs on that target', () => {
    strip({ kind: 'tab', key: 'a' }, { running: new Set(['staging']) });
    const busy = screen.getByRole('tab', { name: /staging/ });
    expect(busy.querySelector('.dot')).toBeNull();
    expect(within(busy).getByRole('img', { name: 'An operation is running' })).toBeDefined();
    expect(screen.getByRole('tab', { name: 'prod-eu' }).querySelector('.dot')).not.toBeNull();
  });

  test('a delivered pulse lights its tab by the target NAME, never the tab key (WI-839)', () => {
    // staging's pulse only, though prod-eu holds the first key: the match is by name.
    strip(
      { kind: 'tab', key: 'a' },
      { pulses: [pulse({ target: 'staging', health: 'attention', approvals: 2 })] },
    );
    const lit = screen.getByRole('tab', { name: 'staging' });
    expect(lit.querySelector('.dot')?.getAttribute('data-tone')).toBe('warn');
    expect(within(lit).getByRole('img', { name: 'Needs attention (last reported)' })).toBeDefined();
    expect(lit.querySelector('.badge')?.textContent).toContain('2');
    const missing = screen.getByRole('tab', { name: 'prod-eu' });
    expect(missing.querySelector('.dot')?.getAttribute('data-tone')).toBe('unknown');
    expect(within(missing).getByRole('img', { name: 'Status unavailable' })).toBeDefined();
    expect(missing.querySelector('.badge')?.getAttribute('title')).toBe(
      'Approval count unavailable',
    );
  });

  test('the tab keeps its identity while its pulse follows a rename of the target it shows', () => {
    const onShow = mock();
    const base = (tabs: readonly TargetTab[], pulses: readonly TargetPulse[]) => ({
      tabs,
      view: { kind: 'tab', key: 'a' } as View,
      os: 'windows' as const,
      running: new Set<string>(),
      pulses,
      onShow,
      onClose: mock(),
      onNewTab: mock(),
    });
    const { rerender } = render(
      <TabStrip {...base([TABS[0] as TargetTab], [pulse({ health: 'ok' })])} />,
    );
    expect(
      within(screen.getByRole('tab', { name: 'prod-eu' })).getByRole('img', {
        name: 'Healthy (last reported)',
      }),
    ).toBeDefined();
    // Same key, new name: the tab is stable, the pulse follows the new target string.
    rerender(
      <TabStrip
        {...base(
          [{ key: 'a', target: 'prod-eu2', section: 'overview' }],
          [pulse({ target: 'prod-eu2', health: 'failing', approvals: 1 })],
        )}
      />,
    );
    const renamed = screen.getByRole('tab', { name: 'prod-eu2' });
    expect(renamed.id).toBe(tabId('a'));
    expect(within(renamed).getByRole('img', { name: 'Failing (last reported)' })).toBeDefined();
    expect(renamed.querySelector('.badge')?.textContent).toContain('1');
  });

  test('a pulse that cannot count says ? and names the native reason, or its lack', () => {
    strip(
      { kind: 'tab', key: 'a' },
      { pulses: [pulse({ approvalsUnknownReason: 'no kubectl on this computer' })] },
    );
    const said = screen.getByRole('tab', { name: 'prod-eu' }).querySelector('.badge');
    expect(said?.getAttribute('title')).toBe('no kubectl on this computer');
    expect(said?.textContent).toContain('no kubectl on this computer');
    cleanup();
    strip({ kind: 'tab', key: 'a' }, { pulses: [pulse()] });
    const bare = screen.getByRole('tab', { name: 'prod-eu' }).querySelector('.badge');
    expect(bare?.getAttribute('title')).toBe('Approval count unavailable');
    expect(bare?.textContent).toContain('Approval count unavailable');
  });

  test('a known zero count shows nothing visually, but the description says it', () => {
    strip({ kind: 'tab', key: 'a' }, { pulses: [pulse({ approvals: 0 })] });
    expect(screen.getByRole('tab', { name: 'prod-eu' }).querySelector('.badge')).toBeNull();
    expect(
      screen.getByRole('tab', {
        name: 'prod-eu',
        description: 'Health unavailable · no approvals waiting · Last check unavailable',
      }),
    ).toBeDefined();
  });

  test.each([
    [
      'a delivered pulse',
      { health: 'attention', approvals: 2, checkedAt: 1_762_368_000_000 } as Partial<TargetPulse>,
      'Needs attention (last reported) · 2 approvals waiting · Last check 2025-11-05T18:40:00.000Z',
    ],
    [
      'an unknown count with a native reason',
      {
        approvals: null,
        approvalsUnknownReason: 'no kubectl on this computer',
      } as Partial<TargetPulse>,
      'Health unavailable · no kubectl on this computer · Last check unavailable',
    ],
    [
      'a missing pulse',
      null,
      'Status unavailable · Approval count unavailable · Last check unavailable',
    ],
  ] as const)(
    'WI-839: the tab description computes %s from the actual pulse',
    (_what, over, wanted) => {
      strip({ kind: 'tab', key: 'a' }, { pulses: over === null ? undefined : [pulse(over)] });
      const tab = screen.getByRole('tab', { name: 'prod-eu', description: wanted });
      expect(tab.getAttribute('aria-describedby')).toBe(tabDescId('a'));
      // The pointer's title is the same native sentence.
      expect(tab.getAttribute('title')).toBe(wanted);
      expect(document.getElementById(tabDescId('a'))?.textContent).toBe(wanted);
    },
  );

  test('WI-839: a running operation takes the description slot the pulse holds, count stays exact', () => {
    strip(
      { kind: 'tab', key: 'a' },
      { running: new Set(['prod-eu']), pulses: [pulse({ approvals: 3 })] },
    );
    expect(
      screen.getByRole('tab', {
        name: 'prod-eu',
        description: 'An operation is running · 3 approvals waiting · Last check unavailable',
      }),
    ).toBeDefined();
  });

  test('WI-839: the description follows a rename by target string on the same stable tab', () => {
    const onShow = mock();
    const base = (tabs: readonly TargetTab[], pulses: readonly TargetPulse[]) => ({
      tabs,
      view: { kind: 'tab', key: 'a' } as View,
      os: 'windows' as const,
      running: new Set<string>(),
      pulses,
      onShow,
      onClose: mock(),
      onNewTab: mock(),
    });
    const { rerender } = render(
      <TabStrip {...base([TABS[0] as TargetTab], [pulse({ health: 'ok' })])} />,
    );
    expect(
      screen.getByRole('tab', {
        name: 'prod-eu',
        description:
          'Healthy (last reported) · Approval count unavailable · Last check unavailable',
      }),
    ).toBeDefined();
    rerender(
      <TabStrip
        {...base(
          [{ key: 'a', target: 'prod-eu2', section: 'overview' }],
          [pulse({ target: 'prod-eu2', health: 'failing', approvals: 1 })],
        )}
      />,
    );
    expect(
      screen.getByRole('tab', {
        name: 'prod-eu2',
        description: 'Failing (last reported) · 1 approvals waiting · Last check unavailable',
      }),
    ).toBeDefined();
    expect(screen.getByRole('tab', { name: 'prod-eu2' }).getAttribute('aria-describedby')).toBe(
      tabDescId('a'),
    );
  });

  test('notifications off keep the health fact, say the switch, and keep the tone', () => {
    strip({ kind: 'tab', key: 'a' }, { pulses: [pulse({ enabled: false, health: 'failing' })] });
    const tab = screen.getByRole('tab', { name: 'prod-eu' });
    expect(
      within(tab).getByRole('img', { name: 'Notifications off · Failing (last reported)' }),
    ).toBeDefined();
    expect(tab.querySelector('.dot')?.getAttribute('data-tone')).toBe('err');
  });

  test('a running operation replaces the dot alone; the approval badge stands', () => {
    strip(
      { kind: 'tab', key: 'a' },
      { running: new Set(['prod-eu']), pulses: [pulse({ approvals: 3 })] },
    );
    const busy = screen.getByRole('tab', { name: 'prod-eu' });
    expect(busy.querySelector('.dot')).toBeNull();
    expect(within(busy).getByRole('img', { name: 'An operation is running' })).toBeDefined();
    expect(busy.querySelector('.badge')?.textContent).toContain('3');
  });

  test('with no pulse answer yet, the tab still projects the missing pulse, never a healthy zero', () => {
    strip({ kind: 'tab', key: 'a' });
    const tab = screen.getByRole('tab', { name: 'prod-eu' });
    const dot = tab.querySelector('.dot');
    expect(dot?.getAttribute('data-tone')).toBe('unknown');
    expect(within(tab).getByRole('img', { name: 'Status unavailable' })).toBeDefined();
    expect(tab.querySelector('.badge')?.getAttribute('title')).toBe('Approval count unavailable');
  });

  test('WI-971: the shown tab wears its own Overview read — a known zero is said, not ?', () => {
    strip({ kind: 'tab', key: 'a' }, { foreground: { approvals: 0, health: 'ok' } });
    const tab = screen.getByRole('tab', { name: 'prod-eu' });
    // The sourced dot names its source; a known zero hides the badge, never a fake ?.
    expect(tab.querySelector('.dot')?.getAttribute('data-tone')).toBe('ok');
    expect(
      within(tab).getByRole('img', { name: 'Healthy · from the current Overview read' }),
    ).toBeDefined();
    expect(tab.querySelector('.badge')).toBeNull();
    expect(
      screen.getByRole('tab', {
        name: 'prod-eu',
        description: 'Healthy · no approvals waiting · from the current Overview read',
      }),
    ).toBeDefined();
  });

  test('WI-971: a sourced count shows its badge and the sourced sentence', () => {
    strip({ kind: 'tab', key: 'a' }, { foreground: { approvals: 2, health: 'attention' } });
    const tab = screen.getByRole('tab', { name: 'prod-eu' });
    expect(tab.querySelector('.dot')?.getAttribute('data-tone')).toBe('warn');
    expect(tab.querySelector('.badge')?.textContent).toContain('2');
    expect(
      screen.getByRole('tab', {
        name: 'prod-eu',
        description: 'Needs attention · 2 approvals waiting · from the current Overview read',
      }),
    ).toBeDefined();
  });

  test('WI-971: the shown tab prefers its fresh read over the background pulse; others keep theirs', () => {
    strip(
      { kind: 'tab', key: 'a' },
      {
        pulses: [pulse({ target: 'staging', health: 'failing', approvals: 5 })],
        foreground: { approvals: 0, health: 'ok' },
      },
    );
    // The shown tab says the read's zero, not the pulse's absence.
    const shownTab = screen.getByRole('tab', { name: 'prod-eu' });
    expect(shownTab.querySelector('.badge')).toBeNull();
    expect(
      screen.getByRole('tab', {
        name: 'prod-eu',
        description: 'Healthy · no approvals waiting · from the current Overview read',
      }),
    ).toBeDefined();
    // The background tab keeps its pulse projection untouched — no facts mixed.
    const background = screen.getByRole('tab', { name: 'staging' });
    expect(background.querySelector('.dot')?.getAttribute('data-tone')).toBe('err');
    expect(background.querySelector('.badge')?.textContent).toContain('5');
    expect(
      screen.getByRole('tab', {
        name: 'staging',
        description: 'Failing (last reported) · 5 approvals waiting · Last check unavailable',
      }),
    ).toBeDefined();
  });

  test('WI-971: without a sourced read the shown tab keeps the accepted pulse sentence', () => {
    strip({ kind: 'tab', key: 'a' }, { pulses: [pulse()] });
    expect(
      screen.getByRole('tab', {
        name: 'prod-eu',
        description: 'Health unavailable · Approval count unavailable · Last check unavailable',
      }),
    ).toBeDefined();
  });
});
