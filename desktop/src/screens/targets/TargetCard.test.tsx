// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The card's pulse line (WI-839): whatever the Shell's one query delivered, projected and said
// back — the dot's sentence, the badge's count or ?, notifications off in the open, the last
// check said for a screen reader and a pointer. Nothing derived; without a pulse, unavailable.
import { expect, mock, test } from 'bun:test';
import { render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import type { TargetPulse } from '../../ipc/generated/TargetPulse';
import { targetSummary } from '../../test/fixtures';
import { TargetCard } from './TargetCard';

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

const card = (pulse?: TargetPulse, name = 'prod-eu') =>
  render(
    <TargetCard
      target={targetSummary({ name, isCliDefault: false })}
      open={false}
      pulse={pulse}
      onOpen={() => {}}
      onMakeDefault={() => {}}
    />,
  );

test('a card is an article with two buttons: open (or switch) and make default', async () => {
  const onOpen = mock();
  const onMakeDefault = mock();
  render(
    <TargetCard
      target={targetSummary({ name: 'staging', isCliDefault: false })}
      open={false}
      onOpen={onOpen}
      onMakeDefault={onMakeDefault}
    />,
  );
  const card = screen.getByRole('article', { name: 'staging' });
  expect(card.textContent).toContain('hetzner-cloud · nbg1');
  expect(card.textContent).toContain('Team (T2)');
  expect(card.textContent).toContain('server type cx22');
  const open = within(card).getByRole('button', { name: 'Open staging' });
  expect(open.textContent).toBe('Open in new tab');
  const user = userEvent.setup();
  await user.click(open);
  await user.click(within(card).getByRole('button', { name: 'Make staging the CLI default' }));
  expect(onOpen).toHaveBeenCalledWith('staging');
  expect(onMakeDefault).toHaveBeenCalledWith('staging');
});

test('the CLI default has its tag and no make-default button; an open target switches', () => {
  render(<TargetCard target={targetSummary()} open onOpen={() => {}} onMakeDefault={() => {}} />);
  const card = screen.getByRole('article', { name: 'prod-eu' });
  expect(within(card).getByText('CLI default')).toBeDefined();
  expect(within(card).queryByRole('button', { name: /CLI default/ })).toBeNull();
  expect(within(card).getByRole('button', { name: 'Switch to prod-eu' }).textContent).toBe(
    'Switch to tab',
  );
});

test('what is not set says so', () => {
  render(
    <TargetCard
      target={targetSummary({ region: null, serverType: null, defaultTier: null, tierLevel: null })}
      open={false}
      onOpen={() => {}}
      onMakeDefault={() => {}}
    />,
  );
  const card = screen.getByRole('article', { name: 'prod-eu' });
  expect(card.textContent).toContain('hetzner-cloud · region not set');
  expect(card.textContent).toContain('server type not set');
  expect(card.textContent).toContain('Default tier not set');
});

test('WI-839: the delivered pulse is said back — tone, sentence, count, last check', () => {
  card(
    pulse({ target: 'staging', health: 'attention', approvals: 4, checkedAt: 1_762_368_000_000 }),
    'staging',
  );
  const cardEl = screen.getByRole('article', { name: 'staging' });
  expect(cardEl.querySelector('.dot')?.getAttribute('data-tone')).toBe('warn');
  expect(
    within(cardEl).getByRole('img', { name: 'Needs attention (last reported)' }),
  ).toBeDefined();
  expect(within(cardEl).getByText('4')).toBeDefined();
  expect(cardEl.textContent).toContain('Last check 2025-11-05T18:40:00.000Z');
  const line = cardEl.querySelector('.target-card-pulse');
  expect(line?.getAttribute('title')).toBe(
    'Needs attention (last reported) · Last check 2025-11-05T18:40:00.000Z',
  );
  expect(within(cardEl).queryByText('Notifications off')).toBeNull();
});

test('WI-839: a known zero shows no badge; an unknown count shows ? with the reason', () => {
  card(pulse({ approvals: 0 }));
  expect(screen.getByRole('article', { name: 'prod-eu' }).querySelector('.badge')).toBeNull();
  card(pulse({ approvals: null, approvalsUnknownReason: 'no kubectl on this computer' }));
  const said = screen.getAllByRole('article', { name: 'prod-eu' })[1]?.querySelector('.badge');
  expect(said?.getAttribute('title')).toBe('no kubectl on this computer');
  expect(said?.textContent).toContain('?');
});

test('WI-839: notifications off are a visible tag and stay distinct from the health verdict', () => {
  card(pulse({ enabled: false, health: 'ok' }));
  const cardEl = screen.getByRole('article', { name: 'prod-eu' });
  expect(within(cardEl).getByText('Notifications off')).toBeDefined();
  expect(
    within(cardEl).getByRole('img', { name: 'Notifications off · Healthy (last reported)' }),
  ).toBeDefined();
  expect(cardEl.querySelector('.dot')?.getAttribute('data-tone')).toBe('ok');
});

test('WI-839: without a pulse the card says status unavailable, never a healthy zero', () => {
  card(undefined);
  const cardEl = screen.getByRole('article', { name: 'prod-eu' });
  expect(within(cardEl).getByRole('img', { name: 'Status unavailable' })).toBeDefined();
  expect(cardEl.textContent).toContain('Last check unavailable');
  expect(cardEl.querySelector('.badge')?.getAttribute('title')).toBe('Approval count unavailable');
  expect(within(cardEl).queryByText('Notifications off')).toBeNull();
});
