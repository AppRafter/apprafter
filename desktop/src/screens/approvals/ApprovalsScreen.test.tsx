// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Approvals page (D.7, WI-1180) against typed literals and the generated H1 access
// pack: the read gates the body exactly as the Applications list's does — pending, the
// invite, rejected, the whole ClusterReach, the honest empty `[]`, and the reached rows
// in the CLI's own cell words (every phase, unmeasured never 0 or an invented word). The
// row's one control is the host-wired exact-address open; no decision control is
// advertised anywhere. No IPC anywhere: the screen takes its read as a prop.
import { describe, expect, mock, test } from 'bun:test';
import { fireEvent, render, screen } from '@testing-library/react';
import type { ClusterReach } from '../../ipc/generated/ClusterReach';
import { H1_ACCESS_FIXTURES } from '../../ipc/generated/fixtures/h1-access';
import type { LiveRead } from '../../ipc/generated/LiveRead';
import type { MigrationPlanRow } from '../../ipc/generated/MigrationPlanRow';
import type { UiError } from '../../ipc/generated/UiError';
import type { AccessActions } from '../access/AccessState';
import { ApprovalsScreen, type ApprovalsScreenProps } from './ApprovalsScreen';

const pack = H1_ACCESS_FIXTURES;
const NOW = pack.at + 90_000;
const CONTACT = pack.at - 90_000;

const actions = (): AccessActions => ({
  retry: mock(),
  doctor: mock(),
  openTarget: mock(),
  toolchain: mock(),
  security: mock(),
});

/** Two honest rows: a waiting destructive plan, a decided one, and a factless object. */
const ROWS: MigrationPlanRow[] = [
  {
    namespace: 'shop',
    name: 'shop-1',
    scope: 'app',
    classification: 'destructive',
    phase: 'pending-approval',
  },
  {
    namespace: 'shop',
    name: 'shop-2',
    scope: 'app',
    classification: null,
    phase: 'completed',
  },
  {
    namespace: 'apprafter-system',
    name: 'platform-bump',
    scope: 'platform',
    classification: 'requires-restart',
    phase: 'pending-approval',
  },
];

const reachOf = (id: keyof typeof pack.reaches): ClusterReach => pack.reaches[id];

function readOf(report: MigrationPlanRow[] | null, reach: ClusterReach = reachOf('reached')) {
  const value: LiveRead<MigrationPlanRow[]> = { reach, report, at: pack.at };
  return { status: 'ready', value } as const satisfies ApprovalsScreenProps['read'];
}

const baseProps = {
  target: 'prod-eu',
  lastContact: CONTACT,
  now: NOW,
  fetching: false,
  polling: true,
  lastReadAt: pack.at,
  refreshOpen: true,
} as const;

function renderApprovals(
  read: ApprovalsScreenProps['read'],
  overrides: Partial<ApprovalsScreenProps> = {},
  acts: AccessActions = actions(),
) {
  return render(<ApprovalsScreen {...baseProps} {...overrides} actions={acts} read={read} />);
}

test('a reached read lists every phase in cluster order with the CLI’s cell words', () => {
  renderApprovals(readOf(ROWS));
  expect(screen.getByText('shop-1')).toBeTruthy();
  expect(screen.getByText('shop-2')).toBeTruthy();
  expect(screen.getByText('platform-bump')).toBeTruthy();
  expect(screen.getByText('apprafter-system')).toBeTruthy();
  expect(screen.getByText('platform')).toBeTruthy();
  // The decided plan is a row, not a lie: every phase, exactly the object's word.
  expect(screen.getByText('completed')).toBeTruthy();
  expect(screen.getAllByText('pending-approval').length).toBe(2);
  // An absent classification is the unmeasured marker, never an invented word.
  expect(screen.getByText('—')).toBeTruthy();
  // The workflow guidance, said once.
  expect(screen.getByRole('note').textContent).toContain('Opening a plan inspects its full facts');
});

test('a reached empty list is the honest zero, never a failure or a filter', () => {
  renderApprovals(readOf([]));
  expect(screen.getByText('No MigrationPlans in any namespace')).toBeTruthy();
  expect(screen.getByText(/nothing failed, nothing is waiting for a person/)).toBeTruthy();
  expect(screen.queryByRole('table')).toBeNull();
});

test('a non-reached cluster is its access state with no table under it', () => {
  for (const id of Object.keys(pack.reaches) as (keyof typeof pack.reaches)[]) {
    if (id === 'reached') continue;
    const { unmount } = renderApprovals(readOf(null, reachOf(id)));
    expect(screen.queryByRole('table')).toBeNull();
    unmount();
  }
});

test('a refused read never dresses up as no plans', () => {
  renderApprovals(readOf([], reachOf('failed')));
  expect(screen.queryByRole('table')).toBeNull();
  expect(screen.queryByText('No MigrationPlans in any namespace')).toBeNull();
});

test('a pending read is the reading panel, and an idle paused one is the invite', () => {
  const reading = renderApprovals({ status: 'pending' }, { fetching: true });
  expect(reading.container.textContent).toContain('Reading migration plans…');
  reading.unmount();
  const invite = renderApprovals({ status: 'pending' }, { polling: false });
  expect(invite.container.textContent).toContain('Not read yet');
  invite.unmount();
});

test('a rejected read is the couldn’t-read panel with the error’s own words', () => {
  const error: UiError = {
    code: 'apprafter::cluster::kube_failed',
    message: 'the cluster API request failed (forbidden): the migration plans',
    help: null,
    causes: [],
    fields: {},
  };
  renderApprovals({ status: 'error', error });
  expect(screen.getByText(/forbidden/)).toBeTruthy();
});

test('the name cell opens the row’s own exact address only where wired and identified', () => {
  const onOpenPlan = mock((_namespace: string, _name: string): void => undefined);
  renderApprovals(readOf(ROWS), { onOpenPlan });
  fireEvent.click(screen.getByRole('button', { name: 'shop/shop-1' }));
  expect(onOpenPlan.mock.calls).toEqual([['shop', 'shop-1']]);
  // The other equal name is its own button, addressed by its own namespace.
  fireEvent.click(screen.getByRole('button', { name: 'apprafter-system/platform-bump' }));
  expect(onOpenPlan.mock.calls).toEqual([
    ['shop', 'shop-1'],
    ['apprafter-system', 'platform-bump'],
  ]);
  // A row without its full identity navigates nowhere: no button is rendered for it.
  const rows: MigrationPlanRow[] = [
    {
      namespace: null,
      name: 'headless',
      scope: null,
      classification: null,
      phase: 'pending-approval',
    },
  ];
  const { unmount } = renderApprovals(readOf(rows), { onOpenPlan });
  expect(screen.getByText('headless').closest('button')).toBeNull();
  unmount();
});

test('no decision control is advertised anywhere on the page', () => {
  renderApprovals(readOf(ROWS));
  const nav = screen.getByRole('navigation', { name: 'Migration plans' });
  expect(nav.textContent).not.toMatch(/approve|reject/i);
  expect(screen.queryByRole('button', { name: /approve/i })).toBeNull();
  expect(screen.queryByRole('button', { name: /reject/i })).toBeNull();
});

describe('unread screens keep their honesty', () => {
  test('the header carries the section’s own read-only contract', () => {
    renderApprovals(readOf(ROWS));
    expect(screen.getByText('Approvals')).toBeTruthy();
    expect(screen.getByText(/Reading a plan changes nothing/)).toBeTruthy();
  });
});
