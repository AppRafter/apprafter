// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Overview page (WI-672) against the generated H1 fixture pack only: the named status and
// top fixtures narrow through their own LiveRead guards, the catalog ids are read from the
// pack's own status/top maps (a wrong id fails to compile at the closed-key guard), and the
// id lists are asserted equal to Object.keys of those maps, so a future fixture addition can
// never silently drop coverage. No envelope, report or error object is ever built here — the
// only literals are the screen's local UI read union, the spies and machineSku:null. The
// clock is a fixed offset from the pack's own receipt time, never wall time.
import { describe, expect, mock, test } from 'bun:test';
import { render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { D5_MATRIX_FIXTURES } from '../../ipc/generated/fixtures/d5-matrix';
import { D5_REACH_FIXTURES } from '../../ipc/generated/fixtures/d5-reach';
import { H1_SCREEN_FIXTURES } from '../../ipc/generated/fixtures/h1-screens';
import type { LiveRead } from '../../ipc/generated/LiveRead';
import type { StatusReport } from '../../ipc/generated/StatusReport';
import type { TopRead } from '../../ipc/generated/TopRead';
import type { AccessActions } from '../access/AccessState';
import { OverviewScreen, type OverviewScreenProps } from './OverviewScreen';

const pack = H1_SCREEN_FIXTURES;

type StatusFixtureId = keyof typeof pack.status;
type TopFixtureId = keyof typeof pack.top;

// The clock the page is given: fixed offsets from the pack's own receipt time, never wall time.
const NOW = pack.at + 90_000;
const LATER = pack.at + 172_800_000;
const CONTACT = pack.at - 90_000;

/** Every status catalog id in the pack, read from it — none guessed, none dropped. */
const STATUS_IDS: readonly StatusFixtureId[] = [
  'status-approvals-pending',
  'status-applications-attention',
  'status-applications-forbidden',
  'status-backup-not-known',
  'status-backup-not-reported',
  'status-backup-working',
  'status-backups-failing',
  'status-healthy',
  'status-naming-forbidden',
  'status-not-bootstrapped',
  'status-plans-forbidden',
  'status-platform-forbidden',
  'status-unauthorized',
  'status-unreachable',
  'status-upgrade-available',
  'status-ctor-failed',
  'status-ctor-no-cluster-not-cached',
  'status-ctor-no-cluster-not-provisioned',
  'status-ctor-store-refused',
  'status-ctor-tool-missing',
];

/** Every top catalog id in the pack, read from it — the absences included. */
const TOP_IDS: readonly TopFixtureId[] = [
  'top-cpu-overcommitted',
  'top-measured-with-other',
  'top-unmeasured-with-other',
  'top-not-ready-cordoned',
  'top-no-nodes',
  'top-no-node-list',
  'top-forbidden',
  'top-ctor-failed',
  'top-ctor-no-cluster-not-cached',
  'top-ctor-no-cluster-not-provisioned',
  'top-ctor-store-refused',
  'top-ctor-tool-missing',
  'top-store-refused',
  'top-unauthorized',
  'top-unreachable',
];

/** A closed-key lookup: an id outside the pack's own map fails to compile, never invents. */
function statusReadOf(id: StatusFixtureId): LiveRead<StatusReport> {
  const read = pack.status[id];
  if (read === undefined) throw new Error(`${id} is a status catalog id`);
  return read;
}

function topReadOf(id: TopFixtureId): LiveRead<TopRead> {
  const read = pack.top[id];
  if (read === undefined) throw new Error(`${id} is a top catalog id`);
  return read;
}

// The D.5 matrix pack (WI-686): its receipt epoch equals the H1 pack's, so NOW/LATER/CONTACT
// age both. The D5 catalog ids come off the pack's own closed-key maps, no envelope, report
// or outcome object is ever built here, and no D5 fixture is modified.
const D5 = D5_MATRIX_FIXTURES;

type D5StatusFixtureId = keyof typeof D5.status;
type D5TopFixtureId = keyof typeof D5.top;

/** A closed-key lookup: an id outside the D5 pack's own status map fails to compile. */
function d5StatusReadOf(id: D5StatusFixtureId): LiveRead<StatusReport> {
  const read = D5.status[id];
  if (read === undefined) throw new Error(`${id} is a D5 status catalog id`);
  return read;
}

/** A closed-key lookup: an id outside the D5 pack's own top map fails to compile. */
function d5TopReadOf(id: D5TopFixtureId): LiveRead<TopRead> {
  const read = D5.top[id];
  if (read === undefined) throw new Error(`${id} is a D5 top catalog id`);
  return read;
}

// The D.5 reach pack (WI-689): the one real failed-open status read and the one genuine
// server-type projection, each under the pack's own closed keys. Its receipt epoch equals
// the H1 pack's, so NOW/CONTACT age it too. No envelope, report or error object is ever
// built here, and no reach fixture is modified.
const REACH = D5_REACH_FIXTURES;

/** A closed-key lookup: an id outside the reach pack's own status map fails to compile. */
function reachStatusReadOf(id: keyof typeof REACH.status): LiveRead<StatusReport> {
  const read = REACH.status[id];
  if (read === undefined) throw new Error(`${id} is a reach-pack status catalog id`);
  return read;
}

const actions = (): AccessActions => ({
  retry: mock(),
  doctor: mock(),
  openTarget: mock(),
  toolchain: mock(),
});

function renderScreen(props: {
  statusRead: OverviewScreenProps['statusRead'];
  topRead?: OverviewScreenProps['topRead'];
  now?: number;
  machineSku?: OverviewScreenProps['machineSku'];
  onOpenNode?: OverviewScreenProps['onOpenNode'];
}) {
  const acts = actions();
  const view = render(
    <OverviewScreen
      target={pack.target}
      now={props.now ?? NOW}
      lastContact={CONTACT}
      actions={acts}
      statusRead={props.statusRead}
      topRead={props.topRead ?? { status: 'pending' }}
      machineSku={props.machineSku ?? null}
      {...(props.onOpenNode !== undefined && { onOpenNode: props.onOpenNode })}
    />,
  );
  return { acts, view };
}

function cardOf(title: string): HTMLElement {
  const card = screen.getByRole('heading', { name: title }).closest('section');
  if (card === null) throw new Error(`the ${title} card renders`);
  return card;
}

function rowCells(table: HTMLElement, index: number): Array<string> {
  const row = within(table).getAllByRole('row')[index];
  if (row === undefined) throw new Error(`row ${index} renders`);
  return within(row)
    .getAllByRole('cell')
    .map((cell) => cell.textContent ?? '');
}

describe('OverviewScreen', () => {
  test('a pending primary status hides even a ready node and resource read', () => {
    const { view } = renderScreen({
      statusRead: { status: 'pending' },
      topRead: { status: 'ready', value: topReadOf('top-measured-with-other') },
    });
    expect(screen.getByRole('heading', { name: 'Reading status…' })).toBeDefined();
    expect(view.container.querySelector('.card')).toBeNull();
    expect(view.container.querySelector('table')).toBeNull();
    expect(view.container.textContent ?? '').not.toContain('skunkworks');
  });

  test('the primary fence rejection hides every fact, including a ready top read', () => {
    const { acts, view } = renderScreen({
      statusRead: { status: 'error', error: pack.fence },
      topRead: { status: 'ready', value: topReadOf('top-measured-with-other') },
    });
    expect(screen.getByRole('heading', { name: 'Live reads are off in this build' })).toBeDefined();
    const fenceText =
      'This development build reads clusters only of a store inside APPRAFTER_SANDBOX.';
    expect(screen.getByText(fenceText)).toBeDefined();
    expect(view.container.querySelector('.card')).toBeNull();
    expect(view.container.querySelectorAll('button')).toHaveLength(0);
    expect(view.container.textContent ?? '').not.toContain('skunkworks');
    expect(acts.retry).not.toHaveBeenCalled();
    expect(acts.doctor).not.toHaveBeenCalled();
  });

  test('a generic rejected primary read is the couldn’t-read panel, never facts', async () => {
    const failed = statusReadOf('status-unreachable');
    if (failed.reach.status !== 'unreachable') throw new Error('the fixture’s read is unreachable');
    const { acts, view } = renderScreen({
      statusRead: { status: 'error', error: failed.reach.error },
      topRead: { status: 'ready', value: topReadOf('top-measured-with-other') },
    });
    expect(screen.getByRole('heading', { name: 'Couldn’t read fixture-prod' })).toBeDefined();
    expect(
      screen.getByText('the cluster API request failed (unreachable): no answer within 12 s'),
    ).toBeDefined();
    expect(view.container.querySelector('.card')).toBeNull();
    const user = userEvent.setup();
    await user.click(screen.getByRole('button', { name: 'Retry' }));
    await user.click(screen.getByRole('button', { name: 'Run doctor' }));
    expect(acts.retry).toHaveBeenCalledTimes(1);
    expect(acts.doctor).toHaveBeenCalledTimes(1);
  });

  test('every status catalog answer keys its own surface, and a non-reached cluster hides the secondary read too', () => {
    // List exhaustion: the test's own id set is the pack's whole status map.
    const sortedStatusIds: Array<string> = [...STATUS_IDS].sort();
    expect(sortedStatusIds).toEqual(Object.keys(pack.status).sort());
    const tags = new Set(STATUS_IDS.map((id) => statusReadOf(id).reach.status));
    const reachTags = [
      'failed',
      'no_cluster',
      'not_bootstrapped',
      'reached',
      'store_refused',
      'tool_missing',
      'unauthorized',
      'unreachable',
    ];
    const sortedStatusTags: Array<string> = [...tags].sort();
    expect(sortedStatusTags).toEqual(reachTags.sort());
    const whys = new Set<string>();
    for (const id of STATUS_IDS) {
      const reach = statusReadOf(id).reach;
      if (reach.status === 'no_cluster') whys.add(reach.why);
    }
    expect([...whys].sort()).toEqual(['not_cached', 'not_provisioned']);
    for (const id of STATUS_IDS) {
      const read = statusReadOf(id);
      const acts = actions();
      const { container, unmount } = render(
        <OverviewScreen
          target={pack.target}
          now={NOW}
          lastContact={CONTACT}
          actions={acts}
          statusRead={{ status: 'ready', value: read }}
          topRead={{ status: 'ready', value: topReadOf('top-measured-with-other') }}
          machineSku={null}
        />,
      );
      if (read.reach.status === 'reached') {
        expect(container.querySelector('.card'), id).not.toBeNull();
        expect(container.querySelector('.state-panel'), id).toBeNull();
      } else {
        // B78: the reach alone decides access. A carried partial report (status-unauthorized,
        // status-unreachable) shows nothing, and the ready top read is hidden with it.
        expect(container.querySelector('.card'), id).toBeNull();
        expect(container.querySelector('.state-panel'), id).not.toBeNull();
        expect(container.textContent ?? '', id).not.toContain('skunkworks');
        expect(acts.retry, id).not.toHaveBeenCalled();
        expect(acts.openTarget, id).not.toHaveBeenCalled();
      }
      unmount();
    }
  });

  test('the global health pill is Core’s own verdict, and the upgrade line is the summary’s own report', () => {
    const healthy = renderScreen({
      statusRead: { status: 'ready', value: statusReadOf('status-healthy') },
    });
    const healthyPill = cardOf('Health').querySelector('.pill');
    expect(healthyPill?.getAttribute('data-tone')).toBe('ok');
    expect(healthyPill?.textContent).toBe('OK');
    const healthyText = healthy.view.container.textContent ?? '';
    expect(healthyText.includes('Upgrade available (reported)')).toBe(false);
    healthy.view.unmount();

    const upgrade = renderScreen({
      statusRead: { status: 'ready', value: statusReadOf('status-upgrade-available') },
    });
    const upgradeText = upgrade.view.container.textContent ?? '';
    expect(upgradeText).toContain('Upgrade available (reported)');
    expect(upgradeText).toContain('1.5.0');
    upgrade.view.unmount();

    renderScreen({
      statusRead: { status: 'ready', value: statusReadOf('status-backups-failing') },
    });
    const failingPill = cardOf('Health').querySelector('.pill');
    expect(failingPill?.getAttribute('data-tone')).toBe('err');
    expect(failingPill?.textContent).toBe('FAILING');
  });

  test('pending approvals lead the page in a warn banner with their raw details and ages, and no Review action', () => {
    const { acts, view } = renderScreen({
      statusRead: { status: 'ready', value: statusReadOf('status-approvals-pending') },
    });
    // The banner is the page's first read: it precedes the whole summary-card grid.
    const banner = screen.getByRole('region', { name: 'Approvals waiting' });
    expect(banner.querySelector('.pill')?.getAttribute('data-tone')).toBe('warn');
    expect(screen.getByText('2 plans are waiting for a decision')).toBeDefined();
    const grid = view.container.querySelector('.overview-grid');
    expect(grid).not.toBeNull();
    expect(grid?.previousElementSibling).toBe(banner);
    const card = cardOf('Approvals');
    expect(card.querySelector('.card-note')?.textContent).toBe('2');
    expect(screen.getByText('2 waiting for a decision')).toBeDefined();
    expect(screen.getByText('shop/docs-migration')).toBeDefined();
    expect(screen.getByText('shop/keys-rotation')).toBeDefined();
    const text = view.container.textContent ?? '';
    expect(text).toContain('classification destructive');
    expect(text).toContain('classification Unknown');
    expect(text).toContain('2023-11-14T19:13:20Z · 3 h ago');
    expect(view.container.querySelectorAll('button')).toHaveLength(0);
    expect(acts.retry).not.toHaveBeenCalled();
  });

  test('a refused plans section keeps the count unknown and shows the source detail, never a zero', () => {
    const { view } = renderScreen({
      statusRead: { status: 'ready', value: statusReadOf('status-plans-forbidden') },
    });
    // The refusal leads in the banner with its own reason; the card keeps its unknown count.
    const banner = screen.getByRole('region', { name: 'Approval state unknown' });
    expect(banner.querySelector('.pill')?.getAttribute('data-tone')).toBe('warn');
    expect(
      within(banner).getByText(
        'The plans were not read — Error from server (Forbidden): migrationplans.apprafter.io is forbidden',
      ),
    ).toBeDefined();
    const card = cardOf('Approvals');
    expect(card.querySelector('.card-note')?.textContent).toBe('?');
    expect(
      screen.getByText(
        'Approval state unknown — Error from server (Forbidden): migrationplans.apprafter.io is forbidden',
      ),
    ).toBeDefined();
    const text = view.container.textContent ?? '';
    expect(text).not.toContain('0 waiting');
    expect(text).not.toContain('Review');
  });

  test('a refused applications section stays unknown with its reason, and the other cards survive', () => {
    const { view } = renderScreen({
      statusRead: { status: 'ready', value: statusReadOf('status-applications-forbidden') },
    });
    const card = cardOf('Applications');
    expect(card.querySelector('.card-note')?.textContent).toBe('?');
    expect(
      screen.getByText(
        'Application state unknown — Error from server (Forbidden): application.apprafter.io is forbidden',
      ),
    ).toBeDefined();
    const text = view.container.textContent ?? '';
    expect(text).not.toContain('Checked');
    expect(text).not.toContain('Pinned to a digest');
    expect(cardOf('Health')).toBeDefined();
    expect(cardOf('Platform')).toBeDefined();
    expect(cardOf('Approvals')).toBeDefined();
    expect(view.container.textContent ?? '').toContain('1.4.2');
  });

  test('a refused platform section localizes its failure; backups and conditions stay unknown, the rest survives', () => {
    const { view } = renderScreen({
      statusRead: { status: 'ready', value: statusReadOf('status-platform-forbidden') },
    });
    const detail =
      'Error from server (Forbidden): platformstacks.apprafter.io "default" is forbidden';
    expect(screen.getByText(`The platform stack was not read — ${detail}`)).toBeDefined();
    expect(screen.getByText(`Backup state unknown — ${detail}`)).toBeDefined();
    expect(screen.getByText(`The reported conditions were not read — ${detail}`)).toBeDefined();
    // Known zeros stay known: the plans and applications were read and are empty here.
    expect(cardOf('Applications').querySelector('.card-note')?.textContent).toBe(
      '0 reporting problems or held',
    );
    expect(screen.getByText('No plans are waiting for a decision')).toBeDefined();
    // A known zero is quiet: no approvals banner leads the page.
    expect(screen.queryByRole('region', { name: 'Approvals waiting' })).toBeNull();
    expect(screen.queryByRole('region', { name: 'Approval state unknown' })).toBeNull();
    expect(view.container.textContent ?? '').toContain(detail);
  });

  test('a working backup shows its verdict and its relative last success with full instant tooltip', () => {
    const { view } = renderScreen({
      statusRead: { status: 'ready', value: statusReadOf('status-backup-working') },
    });
    const card = cardOf('Backups');
    expect(within(card).getByText('Working')).toBeDefined();
    const age = within(card).getByText('3 h ago');
    expect(age.getAttribute('title')).toBe('2023-11-14T19:13:20Z');
    expect((view.container.textContent ?? '').includes('Last success')).toBe(true);
  });

  test('a failing backup is an error tone with reason and since, and Core’s retention warning shows raw', () => {
    const { view } = renderScreen({
      statusRead: { status: 'ready', value: statusReadOf('status-backups-failing') },
    });
    const card = cardOf('Backups');
    expect(card.querySelector('.pill')?.getAttribute('data-tone')).toBe('err');
    expect(within(card).getByText('Failing')).toBeDefined();
    expect(within(card).getByText('RunnerOOMKilled')).toBeDefined();
    const since = within(card).getByText('3 h ago');
    expect(since.getAttribute('title')).toBe('2023-11-14T19:13:20Z');
    expect(within(card).getByText('Retention needs attention')).toBeDefined();
    expect(within(card).getByText(/PruneFailed/)).toBeDefined();
    expect(within(card).getByText(/the last prune failed/)).toBeDefined();
    expect(within(card).getByText('Last prune')).toBeDefined();
    expect(within(card).getByText('Not reported')).toBeDefined();
    expect((view.container.textContent ?? '').includes('BackupRetention')).toBe(true);
  });

  test('not-known, not-reported and disabled backups stay distinct, and none of them reads as green', () => {
    const notKnown = renderScreen({
      statusRead: { status: 'ready', value: statusReadOf('status-backup-not-known') },
    });
    const notKnownCard = cardOf('Backups');
    expect(within(notKnownCard).getByText('Not known')).toBeDefined();
    expect(within(notKnownCard).getByText('AwaitingFirstRun')).toBeDefined();
    expect(notKnownCard.querySelector('.pill[data-tone="ok"]')).toBeNull();
    notKnown.view.unmount();

    const notReported = renderScreen({
      statusRead: { status: 'ready', value: statusReadOf('status-backup-not-reported') },
    });
    const notReportedCard = cardOf('Backups');
    expect(within(notReportedCard).getByText('Not reported')).toBeDefined();
    expect((notReportedCard.textContent ?? '').includes('stale')).toBe(false);
    expect(notReportedCard.querySelector('.pill[data-tone="ok"]')).toBeNull();
    notReported.view.unmount();

    const disabled = renderScreen({
      statusRead: { status: 'ready', value: statusReadOf('status-healthy') },
    });
    const disabledCard = cardOf('Backups');
    expect(within(disabledCard).getByText('Not enabled')).toBeDefined();
    expect(disabledCard.querySelector('.pill[data-tone="ok"]')).toBeNull();
    disabled.view.unmount();
  });

  test('a failed naming read reads as registration unknown, never unclaimed; Show all reveals the true unclaimed row', async () => {
    const naming = renderScreen({
      statusRead: { status: 'ready', value: statusReadOf('status-naming-forbidden') },
    });
    expect(screen.getByText('shop/shop-api')).toBeDefined();
    expect(screen.getByText('Registration unknown — names could not be read')).toBeDefined();
    expect(screen.getByText('Application registration names could not be read')).toBeDefined();
    const namingText = naming.view.container.textContent ?? '';
    expect(namingText.includes('Unclaimed application')).toBe(false);
    naming.view.unmount();

    renderScreen({
      statusRead: { status: 'ready', value: statusReadOf('status-applications-attention') },
    });
    const user = userEvent.setup();
    await user.click(screen.getByRole('button', { name: 'Show all 12' }));
    expect(screen.getByText('shop/workload-11')).toBeDefined();
    expect(screen.getByText('Unclaimed application')).toBeDefined();
    expect(screen.getByText('app-00 · prod')).toBeDefined();
  });

  test('the capped attention list stays Core-ordered, one row per workload, and expands locally only', async () => {
    const { acts, view } = renderScreen({
      statusRead: { status: 'ready', value: statusReadOf('status-applications-attention') },
    });
    const card = cardOf('Applications');
    expect(card.querySelector('.card-note')?.textContent).toBe('12 reporting problems or held');
    const attention = within(card).getByRole('list', { name: 'Needs attention' });
    expect(within(attention).getAllByText(/^shop\/workload-/)).toHaveLength(10);
    expect(within(card).getByText('… and 2 more')).toBeDefined();
    expect(within(card).queryByText('shop/workload-11')).toBeNull();
    // The held and the newest fact share workload-00's single row.
    const first = within(attention).getByText('shop/workload-00').closest('li');
    if (first === null) throw new Error('the first problem row renders');
    expect((first.textContent ?? '').includes('Held: EnvSecretMissing')).toBe(true);
    expect((first.textContent ?? '').includes('Newest: OOMKilled')).toBe(true);
    expect(within(card).getByText('Pinned to a digest (1)')).toBeDefined();
    expect((view.container.textContent ?? '').includes('sha256:1111')).toBe(true);
    expect(acts.retry).not.toHaveBeenCalled();
    expect(acts.doctor).not.toHaveBeenCalled();
    expect(acts.openTarget).not.toHaveBeenCalled();
    expect(acts.toolchain).not.toHaveBeenCalled();

    const user = userEvent.setup();
    await user.click(screen.getByRole('button', { name: 'Show all 12' }));
    expect(within(attention).getAllByText(/^shop\/workload-/)).toHaveLength(12);
    expect(within(card).queryByText('… and 2 more')).toBeNull();
    expect(within(card).queryByRole('button')).toBeNull();
    expect(acts.retry).not.toHaveBeenCalled();
    expect(acts.doctor).not.toHaveBeenCalled();
    expect(acts.openTarget).not.toHaveBeenCalled();
    expect(acts.toolchain).not.toHaveBeenCalled();
  });

  test('every top catalog answer localizes into Resources and Nodes only, and B78 keeps the primary report', () => {
    // List exhaustion: the test's own id set is the pack's whole top map.
    const sortedTopIds: Array<string> = [...TOP_IDS].sort();
    expect(sortedTopIds).toEqual(Object.keys(pack.top).sort());
    const tags = new Set(TOP_IDS.map((id) => topReadOf(id).reach.status));
    const reachTags = [
      'failed',
      'no_cluster',
      'reached',
      'store_refused',
      'tool_missing',
      'unauthorized',
      'unreachable',
    ];
    const sortedTopTags: Array<string> = [...tags].sort();
    expect(sortedTopTags).toEqual(reachTags.sort());
    // No impossible catalog answer is invented: the pack carries no top not-bootstrapped case.
    expect(Object.keys(pack.top).filter((id) => id.includes('not-bootstrapped'))).toEqual([]);
    const primary = statusReadOf('status-healthy');
    for (const id of TOP_IDS) {
      const read = topReadOf(id);
      const { container, unmount } = render(
        <OverviewScreen
          target={pack.target}
          now={NOW}
          lastContact={CONTACT}
          actions={actions()}
          statusRead={{ status: 'ready', value: primary }}
          topRead={{ status: 'ready', value: read }}
          machineSku={null}
        />,
      );
      const text = container.textContent ?? '';
      // B78 runs one way only: a failing secondary never replaces the primary report.
      expect(container.querySelector('.card'), id).not.toBeNull();
      if (read.reach.status !== 'reached') {
        expect(text.includes('did not reach the cluster'), id).toBe(true);
        expect(container.querySelector('.resource-bars'), id).toBeNull();
        expect(screen.queryByRole('table', { name: 'Nodes' }), id).toBeNull();
      } else if (read.report === null) {
        expect(text.includes('answered no report'), id).toBe(true);
      } else if (read.report.status === 'no_nodes') {
        expect(text.includes('No nodes in this cluster'), id).toBe(true);
        expect(screen.queryByRole('table', { name: 'Nodes' }), id).toBeNull();
        expect(container.querySelector('.resource-bars'), id).toBeNull();
      } else if (read.report.status === 'no_node_list') {
        expect(text.includes('No node list in this read'), id).toBe(true);
        expect(screen.queryByRole('table', { name: 'Nodes' }), id).toBeNull();
        expect(container.querySelector('.resource-bars'), id).toBeNull();
      } else {
        expect(container.querySelector('.resource-bars'), id).not.toBeNull();
        expect(screen.queryByRole('table', { name: 'Nodes' }), id).not.toBeNull();
      }
      unmount();
    }
    // A rejected secondary (the pack's own fence sample) and a pending one localize into the
    // two sections and leave the primary facts standing.
    const fence = renderScreen({
      statusRead: { status: 'ready', value: primary },
      topRead: { status: 'error', error: pack.fence },
    });
    expect(
      (fence.view.container.textContent ?? '').includes(
        'The node and resource read was rejected — This development build reads clusters only of a store inside APPRAFTER_SANDBOX.',
      ),
    ).toBe(true);
    expect(cardOf('Health')).toBeDefined();
    fence.view.unmount();
    const pending = renderScreen({
      statusRead: { status: 'ready', value: primary },
      topRead: { status: 'pending' },
    });
    expect(
      (pending.view.container.textContent ?? '').includes('Reading the node and resource read…'),
    ).toBe(true);
    expect(cardOf('Health')).toBeDefined();
    pending.view.unmount();
  });

  test('a measured top draws its buckets including Other, and the node cells show compact numbers with full title', () => {
    const { view } = renderScreen({
      statusRead: { status: 'ready', value: statusReadOf('status-healthy') },
      topRead: { status: 'ready', value: topReadOf('top-measured-with-other') },
    });
    const other = view.container.querySelector('.resource-bar-seg[data-bucket="other"]');
    expect(other).not.toBeNull();
    expect(other?.getAttribute('style') ?? '').toMatch(/width: 5\.26/);
    expect(view.container.textContent ?? '').toContain('Other namespaces: skunkworks');
    expect(view.container.textContent ?? '').toContain('Unscheduled pods: 1');
    const table = screen.getByRole('table', { name: 'Nodes' });
    expect(rowCells(table, 1)).toEqual([
      'solo-1',
      'Unknown',
      'Ready',
      '0.413 cores / 2 cores · req 0.425 cores',
      '1.2 GiB / 3.73 GiB · req 736 MiB',
      '10.77 GiB / 38.71 GiB · req 0 B',
    ]);
    const cpuTitle = within(table).getByText('0.413 cores / 2 cores').closest('.overview-resource');
    expect(cpuTitle?.getAttribute('title')).toBe(
      'capacity 2 cores · requested 0.425 cores · in use 0.413 cores',
    );
  });

  test('an unmeasured top shows dashes, keeps its absence reasons outside the node scroll, and a known zero stays zero', () => {
    const { view } = renderScreen({
      statusRead: { status: 'ready', value: statusReadOf('status-healthy') },
      topRead: { status: 'ready', value: topReadOf('top-unmeasured-with-other') },
    });
    const text = view.container.textContent ?? '';
    expect(text).toContain('— / 2 cores · req 0.425 cores');
    expect(text).toContain('— / 38.71 GiB · req 0 B');
    // Scope to the Nodes table's own scroll: the Reported conditions table scrolls too.
    const scroll =
      screen.queryByRole('table', { name: 'Nodes' })?.closest('.data-table-scroll') ?? null;
    expect(scroll).not.toBeNull();
    expect(scroll?.textContent ?? '').not.toContain('Error from server (NotFound)');
    const notes = view.container.querySelector('.overview-node-notes');
    expect(notes).not.toBeNull();
    expect(scroll?.contains(notes)).toBe(false);
    const noteText = notes?.textContent ?? '';
    expect(noteText.split('could not find the requested resource')).toHaveLength(3);
  });

  test('no-nodes and no-node-list stay two distinct successful absences with no manufactured rows', async () => {
    const user = userEvent.setup();
    const noNodes = renderScreen({
      statusRead: { status: 'ready', value: statusReadOf('status-healthy') },
      topRead: { status: 'ready', value: topReadOf('top-no-nodes') },
    });
    const noNodesText = noNodes.view.container.textContent ?? '';
    expect(noNodesText.includes('No nodes in this cluster')).toBe(true);
    expect(noNodes.view.container.querySelector('.resource-bars')).toBeNull();
    // B78 keeps the primary's own Reported conditions card; on healthy it starts collapsed and expands on summary click.
    expect(screen.queryByRole('table', { name: 'Nodes' })).toBeNull();
    const condCard = cardOf('Reported conditions');
    expect(condCard.querySelector('details')?.open).toBe(false);
    await user.click(within(condCard).getByText('Details'));
    expect(screen.getByRole('table', { name: 'Reported conditions' })).toBeDefined();
    noNodes.view.unmount();

    const noList = renderScreen({
      statusRead: { status: 'ready', value: statusReadOf('status-healthy') },
      topRead: { status: 'ready', value: topReadOf('top-no-node-list') },
    });
    const noListText = noList.view.container.textContent ?? '';
    expect(noListText.includes('No node list in this read')).toBe(true);
    expect(noListText.includes('No nodes in this cluster')).toBe(false);
    expect(noList.view.container.querySelector('.resource-bars')).toBeNull();
    expect(screen.queryByRole('table', { name: 'Nodes' })).toBeNull();
    expect(cardOf('Reported conditions')).toBeDefined();
  });

  test('ready, cordoned and machine facts are direct, and the CPU numbers pass through unmodified', () => {
    const { view } = renderScreen({
      statusRead: { status: 'ready', value: statusReadOf('status-healthy') },
      topRead: { status: 'ready', value: topReadOf('top-not-ready-cordoned') },
    });
    const table = screen.getByRole('table', { name: 'Nodes' });
    expect(rowCells(table, 1)).toEqual([
      'solo-1',
      'Unknown',
      'NotReady · cordoned',
      '0.413 cores / 2 cores · req 0.4 cores',
      '1.2 GiB / 3.73 GiB · req 704 MiB',
      '10.77 GiB / 38.71 GiB · req 0 B',
    ]);
    expect(view.container.querySelector('.overview-node-notes')).toBeNull();
  });

  test('ages follow the supplied clock, the header slot is opt-in, and renders never touch the pack', async () => {
    const before = JSON.stringify(pack);
    const read = statusReadOf('status-approvals-pending');
    const first = render(
      <OverviewScreen
        target={pack.target}
        now={NOW}
        lastContact={CONTACT}
        actions={actions()}
        statusRead={{ status: 'ready', value: read }}
        topRead={{ status: 'pending' }}
        machineSku={null}
      />,
    );
    // The waiting plans' ages live in the banner now, still against the supplied clock.
    const banner = () => screen.getByRole('region', { name: 'Approvals waiting' });
    expect(within(banner()).getAllByText('2023-11-14T19:13:20Z · 3 h ago')).toHaveLength(2);
    expect(first.container.querySelector('.page-actions')).toBeNull();
    const live = mock();
    first.rerender(
      <OverviewScreen
        target={pack.target}
        now={LATER}
        lastContact={CONTACT}
        actions={actions()}
        statusRead={{ status: 'ready', value: read }}
        topRead={{ status: 'pending' }}
        machineSku={null}
        liveControl={
          <button type="button" onClick={live}>
            Own control
          </button>
        }
      />,
    );
    expect(within(banner()).getAllByText('2023-11-14T19:13:20Z · 2 d ago')).toHaveLength(2);
    expect(within(banner()).queryByText(/3 h ago/)).toBeNull();
    expect(first.container.querySelector('.page-actions')).not.toBeNull();
    const user = userEvent.setup();
    await user.click(screen.getByRole('button', { name: 'Own control' }));
    expect(live).toHaveBeenCalledTimes(1);
    first.unmount();
    renderScreen({
      statusRead: { status: 'ready', value: statusReadOf('status-applications-attention') },
      topRead: { status: 'ready', value: topReadOf('top-measured-with-other') },
    }).view.unmount();
    renderScreen({ statusRead: { status: 'error', error: pack.fence } }).view.unmount();
    renderScreen({ statusRead: { status: 'pending' } }).view.unmount();
    expect(JSON.stringify(pack)).toBe(before);
  });

  test('the D5 disk-pressure status keeps Core’s own attention verdict with its true condition, never a green pill', () => {
    // Catalog exhaustion: the D5 status map carries exactly the one measured-pressure read.
    expect([...Object.keys(D5.status)].sort()).toEqual(['status-disk-pressure']);
    const read = d5StatusReadOf('status-disk-pressure');
    if (read.reach.status !== 'reached' || read.report === null) {
      throw new Error('the D5 status fixture reached its cluster with a report');
    }
    // The pill must follow the report's own summary: DiskPressure=true under health=attention.
    expect(read.report.summary.nodeDiskPressure).toBe(true);
    expect(read.report.summary.health).toBe('attention');
    const before = JSON.stringify(D5);
    const { view } = renderScreen({ statusRead: { status: 'ready', value: read } });
    const pill = cardOf('Health').querySelector('.pill');
    expect(pill?.getAttribute('data-tone')).toBe('warn');
    expect(pill?.textContent).toBe('Attention');
    expect(view.container.querySelector('.pill[data-tone="ok"]')).toBeNull();
    // The pressure fact itself reaches the page as the stack's own condition row.
    const conditions = screen.getByRole('table', { name: 'Reported conditions' });
    expect(rowCells(conditions, 4)).toEqual([
      'NodeDiskPressure',
      'True',
      'DiskFillUp',
      "the node's root disk is 96% full",
      'Negative',
      '2023-11-14T22:10:20Z · 4 min ago',
    ]);
    // Known zero counts stay Core's zeros; the absent upgrade line stays absent.
    const text = view.container.textContent ?? '';
    expect(cardOf('Approvals').querySelector('.card-note')?.textContent).toBe('0');
    expect(text).toContain('No plans are waiting for a decision');
    expect(text.includes('Upgrade available (reported)')).toBe(false);
    expect(JSON.stringify(D5)).toBe(before);
  });

  test('the D5 multi-node read preserves Core’s counts and the second node’s honest unknowns', () => {
    // Catalog exhaustion: the D5 top map carries exactly these three reads.
    expect([...Object.keys(D5.top)].sort()).toEqual([
      'top-metrics-name-mismatch',
      'top-multi-node-second-unmeasured',
      'top-zero-capacity',
    ]);
    const { view } = renderScreen({
      statusRead: { status: 'ready', value: d5StatusReadOf('status-disk-pressure') },
      topRead: { status: 'ready', value: d5TopReadOf('top-multi-node-second-unmeasured') },
    });
    const table = screen.getByRole('table', { name: 'Nodes' });
    expect(within(table).getAllByRole('row')).toHaveLength(3);
    expect(rowCells(table, 1)).toEqual([
      'solo-1',
      'Unknown',
      'Ready',
      '0.413 cores / 2 cores · req 0.4 cores',
      '1.2 GiB / 3.73 GiB · req 704 MiB',
      '10.77 GiB / 38.71 GiB · req 0 B',
    ]);
    expect(rowCells(table, 2)).toEqual([
      'solo-2',
      'Unknown',
      'Ready',
      '— / 2 cores · req 0 cores',
      '— / 3.73 GiB · req 0 B',
      '19.56 GiB / 38.71 GiB · req 0 B',
    ]);
    // The shared totals and buckets stay the read's own numbers, known zeros included.
    const text = view.container.textContent ?? '';
    expect(text).toContain('requested 0.4 cores · used by pods 0.009 cores');
    expect(text).toContain('requested 704 MiB · used by pods 60 MiB');
    expect(text).toContain('requested 0 B · used by pods 1.5 MiB');
    // Nothing was coerced: no unknown became 0 or '?', no arithmetic invented a fact.
    expect(text.includes('?')).toBe(false);
    expect(text.includes('NaN')).toBe(false);
    expect(text.includes('Infinity')).toBe(false);
    expect(text.includes('Unscheduled pods')).toBe(false);
    expect(text.includes('Other namespaces')).toBe(false);
    // The unmeasured row is per-node; the read carries no overall absence reason.
    expect(view.container.querySelector('.overview-node-notes')).toBeNull();
  });

  test('the D5 metrics join miss stays an unmeasured row with no invented reason and no inspection wording', () => {
    const { view } = renderScreen({
      statusRead: { status: 'ready', value: d5StatusReadOf('status-disk-pressure') },
      topRead: { status: 'ready', value: d5TopReadOf('top-metrics-name-mismatch') },
    });
    const table = screen.getByRole('table', { name: 'Nodes' });
    expect(rowCells(table, 1)).toEqual([
      'solo-1',
      'Unknown',
      'Ready',
      '— / 2 cores · req 0.4 cores',
      '— / 3.73 GiB · req 704 MiB',
      '10.77 GiB / 38.71 GiB · req 0 B',
    ]);
    // The read names no absence reason, so none is written: the dashes stay bare.
    expect(view.container.querySelector('.overview-node-notes')).toBeNull();
    const text = view.container.textContent ?? '';
    expect(text.includes('not measured')).toBe(false);
    expect(text.includes('?')).toBe(false);
    expect(text.includes('NaN')).toBe(false);
    // A metrics join miss is the read's own gap, not the inspection name guard's wording.
    expect(text.includes('inspection')).toBe(false);
    // The measured totals beside the unmeasured row stay the read's own.
    expect(text).toContain('requested 0.4 cores · used by pods 0.009 cores');
  });

  test('the D5 zero-capacity read shows Rust’s own zeros with no NaN, Infinity or pretend unknown', () => {
    const { view } = renderScreen({
      statusRead: { status: 'ready', value: d5StatusReadOf('status-disk-pressure') },
      topRead: { status: 'ready', value: d5TopReadOf('top-zero-capacity') },
    });
    const table = screen.getByRole('table', { name: 'Nodes' });
    // Every shown line value is the read's own number: zeros stay zeros, the disk's measured
    // use keeps its value, and nothing is reformulated as an absence or a quotient.
    expect(rowCells(table, 1)).toEqual([
      'solo-1',
      'Unknown',
      'Ready',
      '0 cores / 0 cores · req 0 cores',
      '0 B / 0 B · req 0 B',
      '10.77 GiB / 0 B · req 0 B',
    ]);
    expect((table.textContent ?? '').includes('—')).toBe(false);
    const text = view.container.textContent ?? '';
    expect(text).toContain('requested 0 cores · used by pods 0 cores');
    expect(text).toContain('requested 0 B · used by pods 0 B');
    expect(text.includes('NaN')).toBe(false);
    expect(text.includes('Infinity')).toBe(false);
    // The formatter's nonfinite word is lowercase 'unknown'; the capital Unknown here is only
    // the machineSku:null cell, so a case-sensitive check separates them.
    expect(text.includes('unknown')).toBe(false);
  });

  test('the real failed-open status read shows its honest access state and hides even a ready top read', () => {
    // Catalog exhaustion: the reach pack's status map carries exactly the one failed-open read.
    expect([...Object.keys(REACH.status)].sort()).toEqual(['status-open-not-provisioned']);
    expect(REACH.at).toBe(pack.at);
    const read = reachStatusReadOf('status-open-not-provisioned');
    if (read.reach.status !== 'no_cluster' || read.reach.why !== 'not_provisioned') {
      throw new Error('the reach fixture is the failed-open no-cluster read');
    }
    if (read.report === null) throw new Error('the fixture carries its partial report');
    // Unknown stays unknown: the counts behind the fence are null, never zero.
    expect(read.report.summary.health).toBe('unknown');
    expect(read.report.summary.approvals).toBeNull();
    expect(read.report.summary.problemApps).toBeNull();
    const before = JSON.stringify(REACH);
    const { acts, view } = renderScreen({
      statusRead: { status: 'ready', value: read },
      // An otherwise genuine Ready top read: B78 hides it behind the failed-open primary.
      topRead: { status: 'ready', value: topReadOf('top-measured-with-other') },
    });
    expect(screen.getByRole('heading', { name: 'No cluster yet' })).toBeDefined();
    expect(screen.getByText('No server is provisioned for this target.')).toBeDefined();
    expect(screen.getByRole('button', { name: 'Open the target' })).toBeDefined();
    expect(acts.openTarget).not.toHaveBeenCalled();
    // No fact card, no metrics, no false healthy verdict: the reach alone decides access.
    expect(view.container.querySelector('.card')).toBeNull();
    expect(view.container.querySelector('table')).toBeNull();
    expect(view.container.querySelector('.resource-bars')).toBeNull();
    expect(view.container.querySelector('.pill[data-tone="ok"]')).toBeNull();
    const text = view.container.textContent ?? '';
    expect(text.includes('Healthy')).toBe(false);
    expect(text.includes('skunkworks')).toBe(false);
    expect(text.includes('solo-1')).toBe(false);
    // The carried report's own target never leaks, and unknown counts never read as zero.
    expect(text.includes('fixture-solo')).toBe(false);
    expect(text.includes('0 waiting')).toBe(false);
    expect(text.includes('0 reporting problems')).toBe(false);
    expect(JSON.stringify(REACH)).toBe(before);
  });

  test('the genuine configuration machine SKU reaches the page as its own Machine cell', () => {
    // The reach pack's one server-type projection, passed as the pure machineSku prop:
    // a scalar configuration fact, not a report field and not a native summary.
    const sku = REACH.serverType['target-show-server-type'];
    expect(sku).toBe('cx22');
    const { view } = renderScreen({
      statusRead: { status: 'ready', value: statusReadOf('status-healthy') },
      topRead: { status: 'ready', value: topReadOf('top-measured-with-other') },
      machineSku: sku,
    });
    const table = screen.getByRole('table', { name: 'Nodes' });
    // The local Machine cell carries the sku exactly; the rest of the row stays the read's own.
    expect(rowCells(table, 1)).toEqual([
      'solo-1',
      'cx22',
      'Ready',
      '0.413 cores / 2 cores · req 0.425 cores',
      '1.2 GiB / 3.73 GiB · req 736 MiB',
      '10.77 GiB / 38.71 GiB · req 0 B',
    ]);
    expect(view.container.textContent ?? '').toContain('cx22');
  });

  test('a node name becomes an action only when the host gives one, and clicking anywhere on a row opens that node', async () => {
    const inert = renderScreen({
      statusRead: { status: 'ready', value: statusReadOf('status-healthy') },
      topRead: { status: 'ready', value: topReadOf('top-measured-with-other') },
    });
    // No callback, no action invented: the name stays the row's plain text.
    expect(screen.queryByRole('button', { name: 'solo-1' })).toBeNull();
    inert.view.unmount();

    const onOpenNode = mock();
    renderScreen({
      statusRead: { status: 'ready', value: statusReadOf('status-healthy') },
      topRead: { status: 'ready', value: d5TopReadOf('top-multi-node-second-unmeasured') },
      onOpenNode,
    });
    const table = screen.getByRole('table', { name: 'Nodes' });
    expect(within(table).getByRole('button', { name: 'solo-1' })).toBeDefined();
    expect(within(table).getByRole('button', { name: 'solo-2' })).toBeDefined();
    // Clicking the button or any non-button cell in the row opens that exact node once.
    const user = userEvent.setup();
    await user.click(within(table).getByRole('button', { name: 'solo-2' }));
    expect(onOpenNode).toHaveBeenCalledTimes(1);
    expect(onOpenNode).toHaveBeenCalledWith('solo-2');

    const solo1Row = within(table)
      .getByRole('button', { name: 'solo-1' })
      .closest('tr') as HTMLElement;
    expect(solo1Row.hasAttribute('data-clickable')).toBe(true);
    await user.click(within(solo1Row).getAllByRole('cell')[2] as HTMLElement);
    expect(onOpenNode).toHaveBeenCalledTimes(2);
    expect(onOpenNode).toHaveBeenLastCalledWith('solo-1');
  });

  test('the platform card carries the report’s own facts and never a route of its own', () => {
    const { view } = renderScreen({
      statusRead: { status: 'ready', value: statusReadOf('status-healthy') },
    });
    const card = cardOf('Platform');
    // The generic section switch belongs to the Shell sidebar alone: no Platform details
    // action is invented here, with or without a host callback.
    expect(within(card).queryByRole('button')).toBeNull();
    expect(within(card).getByText('Current version')).toBeDefined();
    expect(view.container.textContent ?? '').not.toContain('Platform details');
  });
});
