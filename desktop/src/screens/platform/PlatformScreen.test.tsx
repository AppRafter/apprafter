// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Platform page (WI-671) against the generated H1 fixture pack only: the named platform
// fixtures narrow through their own LiveRead guards, the catalog ids are read from the pack's
// own platform map (a wrong id fails to compile at the closed-key guard), and no envelope,
// report or error object is ever built here — the only literals are the screen's local UI read
// union and the focused pack-derived variants that replace exactly the one list under test
// (every other fact stays the pack's own). Every callback is a spy; the clock is a fixed
// offset from the pack's own receipt time, never wall time.
import { describe, expect, mock, test } from 'bun:test';
import { render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { H1_SCREEN_FIXTURES } from '../../ipc/generated/fixtures/h1-screens';
import type { LiveRead } from '../../ipc/generated/LiveRead';
import type { PlatformDetail } from '../../ipc/generated/PlatformDetail';
import type { PlatformReport } from '../../ipc/generated/PlatformReport';
import { formatLocalTimestamp } from '../../state/timestamps';
import type { AccessActions } from '../access/AccessState';
import { PlatformScreen, type PlatformScreenProps } from './PlatformScreen';

const localDisplay = (iso: string): string => formatLocalTimestamp(iso)?.display ?? iso;

const pack = H1_SCREEN_FIXTURES;

type PlatformFixtureId = keyof typeof pack.platform;

// The clock the page is given: fixed offsets from the pack's own receipt time, never wall time.
const NOW = pack.at + 90_000;
const LATER = pack.at + 172_800_000;
const CONTACT = pack.at - 90_000;

// A verdict tone would be a health claim; the facts page paints none of these anywhere.
const VERDICT_TONES = '[data-tone="ok"],[data-tone="err"],[data-tone="warn"]';

const actions = (): AccessActions => ({
  retry: mock(),
  doctor: mock(),
  openTarget: mock(),
  toolchain: mock(),
});

/** Every platform catalog id in the pack, read from it — none guessed. */
const PLATFORM_IDS: readonly PlatformFixtureId[] = [
  'platform-stack',
  'platform-rich',
  'platform-legacy-rollback',
  'platform-no-stack',
  'platform-ctor-failed',
  'platform-ctor-no-cluster-not-cached',
  'platform-ctor-no-cluster-not-provisioned',
  'platform-ctor-store-refused',
  'platform-ctor-tool-missing',
  'platform-ctor-unauthorized',
  'platform-ctor-unreachable',
];

/** A closed-key lookup: an id outside the pack's own map fails to compile, never invents. */
function platformReadOf(id: PlatformFixtureId): LiveRead<PlatformReport> {
  const read = pack.platform[id];
  if (read === undefined) throw new Error(`${id} is a platform catalog id`);
  return read;
}

/**
 * A focused variant of the pack's own reached read: every fact stays the pack's, and only the
 * one list `change` replaces differs. No fixture is rewritten and nothing is invented — the
 * variant exists so a screen branch the catalog has no fixture of its own for (an empty
 * conditions or history list, a held override without a reported version) still runs against
 * pack facts.
 */
function variantOf(
  id: PlatformFixtureId,
  change: (stack: PlatformDetail) => PlatformDetail,
): LiveRead<PlatformReport> {
  const read = platformReadOf(id);
  if (read.reach.status !== 'reached') throw new Error(`${id} is a reached read`);
  if (read.report === null || read.report.stack === null) {
    throw new Error(`${id} carries a stack`);
  }
  return { ...read, report: { ...read.report, stack: change(read.report.stack) } };
}

function renderScreen(read: PlatformScreenProps['read'], now: number = NOW) {
  const acts = actions();
  const view = render(
    <PlatformScreen
      target={pack.target}
      now={now}
      lastContact={CONTACT}
      actions={acts}
      read={read}
    />,
  );
  return { acts, view };
}

function cardOf(title: string): HTMLElement {
  const card = screen.getByRole('heading', { name: title }).closest('section');
  if (card === null) throw new Error(`the ${title} card renders`);
  return card;
}

function rowValueOf(label: string): string | null {
  const row = screen.getByText(label).closest('.row');
  if (row === null) throw new Error(`${label} has its row`);
  return row.querySelector('.row-value')?.textContent ?? null;
}

function cardLabelsOf(title: string): Array<string | null> {
  return [...cardOf(title).querySelectorAll('.row-label')].map((el) => el.textContent);
}

function rowCells(table: HTMLElement, index: number): Array<string> {
  const row = within(table).getAllByRole('row')[index];
  if (row === undefined) throw new Error(`row ${index} renders`);
  return within(row)
    .getAllByRole('cell')
    .map((cell) => cell.textContent ?? '');
}

describe('PlatformScreen', () => {
  test('a pending read is the reading panel and nothing else', () => {
    const { container } = renderScreen({ status: 'pending' }).view;
    expect(screen.getByRole('heading', { name: 'Reading platform…' })).toBeDefined();
    expect(container.querySelector('.state-icon.spin')).not.toBeNull();
    expect(container.querySelector('.card')).toBeNull();
    expect(container.querySelector('table')).toBeNull();
  });

  test('the fence rejection keeps its own row: no actions, no reach, no facts', () => {
    const { acts, view } = renderScreen({ status: 'error', error: pack.fence });
    expect(screen.getByRole('heading', { name: 'Live reads are off in this build' })).toBeDefined();
    const fenceText =
      'This development build reads clusters only of a store inside APPRAFTER_SANDBOX.';
    expect(screen.getByText(fenceText)).toBeDefined();
    expect(view.container.querySelectorAll('button')).toHaveLength(0);
    expect(view.container.querySelector('.card')).toBeNull();
    expect(acts.retry).not.toHaveBeenCalled();
    expect(acts.doctor).not.toHaveBeenCalled();
  });

  test('a generic rejected read is the couldn’t-read panel, never a reach and never facts', async () => {
    const failed = platformReadOf('platform-ctor-failed');
    if (failed.reach.status !== 'failed') throw new Error('the fixture’s read failed');
    const { acts, view } = renderScreen({ status: 'error', error: failed.reach.error });
    expect(screen.getByRole('heading', { name: 'Couldn’t read fixture-prod' })).toBeDefined();
    expect(
      screen.getByText(
        'the cluster API request failed (other): fixture: the cluster API request failed for another reason',
      ),
    ).toBeDefined();
    expect(view.container.querySelector('.card')).toBeNull();
    const user = userEvent.setup();
    await user.click(screen.getByRole('button', { name: 'Retry' }));
    await user.click(screen.getByRole('button', { name: 'Run doctor' }));
    expect(acts.retry).toHaveBeenCalledTimes(1);
    expect(acts.doctor).toHaveBeenCalledTimes(1);
  });

  test('every catalog answer keys its own surface: facts only when reached, actions stay spies', async () => {
    // The pack's eight reach tags are all present, and both no-cluster whys answer.
    const statuses = new Set(PLATFORM_IDS.map((id) => platformReadOf(id).reach.status));
    expect([...statuses].sort()).toEqual([
      'failed',
      'no_cluster',
      'not_bootstrapped',
      'reached',
      'store_refused',
      'tool_missing',
      'unauthorized',
      'unreachable',
    ]);
    const user = userEvent.setup();
    for (const id of PLATFORM_IDS) {
      const read = platformReadOf(id);
      const acts = actions();
      const { container, unmount } = render(
        <PlatformScreen
          target={pack.target}
          now={NOW}
          lastContact={CONTACT}
          actions={acts}
          read={{ status: 'ready', value: read }}
        />,
      );
      if (read.reach.status === 'reached') {
        expect(container.querySelector('.card'), id).not.toBeNull();
        expect(container.querySelector('.state-panel'), id).toBeNull();
      } else {
        expect(container.querySelector('.card'), id).toBeNull();
        expect(container.querySelector('.state-panel'), id).not.toBeNull();
        expect(screen.queryByRole('heading', { name: 'Version' }), id).toBeNull();
        if (read.reach.status === 'no_cluster') {
          await user.click(screen.getByRole('button', { name: 'Open the target' }));
          expect(acts.openTarget, id).toHaveBeenCalledTimes(1);
        }
      }
      unmount();
    }
  });

  test('the rich stack shows its raw facts, with no derived labels', () => {
    const { view } = renderScreen({
      status: 'ready',
      value: platformReadOf('platform-rich'),
    });
    const versionCard = cardOf('Version');
    expect(within(versionCard).getByText('1.4.2')).toBeDefined();
    expect(within(versionCard).getByText('Target version: 1.4.2')).toBeDefined();
    expect(within(versionCard).getByText('Frozen at 1.4.2')).toBeDefined();

    const availabilityCard = cardOf('Availability');
    expect(within(availabilityCard).getByText('1.5.0')).toBeDefined();
    expect(within(availabilityCard).getByText('Available version (reported)')).toBeDefined();

    const checkCard = cardOf('Upstream check');
    expect(within(checkCard).getByText('3 h ago')).toBeDefined();
    const checkDate = within(checkCard).getByText(localDisplay('2023-11-14T19:13:20Z'));
    expect(checkDate).toBeDefined();
    expect(checkDate.getAttribute('title')).toContain('UTC: 2023-11-14T19:13:20Z');

    expect(cardLabelsOf('Defaults')).toEqual([
      'Autoscaling',
      'Default environment',
      'Channel',
      'Auto-upgrade',
      'Tier',
    ]);
    expect(rowValueOf('Autoscaling')).toBe('up-only');
    expect(rowValueOf('Default environment')).toBe('prod');
    expect(rowValueOf('Channel')).toBe('stable');
    expect(rowValueOf('Auto-upgrade')).toBe('On');
    expect(rowValueOf('Tier')).toBe('1');

    const shown = view.container.textContent ?? '';
    expect(shown).not.toMatch(/newest/i);
    expect(shown).not.toMatch(/upgrade available/i);
    expect(shown).not.toMatch(/up to date/i);
  });

  test('an equal reported available stays a fact: no newest, no upgrade talk, Off and Unpinned', () => {
    const { view } = renderScreen({
      status: 'ready',
      value: platformReadOf('platform-stack'),
    });
    const versionCard = cardOf('Version');
    expect(within(versionCard).getByText('1.4.2')).toBeDefined();
    expect(within(versionCard).getByText('Target version: 1.4.2')).toBeDefined();
    expect(within(versionCard).getByText('Unpinned')).toBeDefined();
    expect(rowValueOf('Auto-upgrade')).toBe('Off');

    const availabilityCard = cardOf('Availability');
    expect(within(availabilityCard).getByText('1.4.2')).toBeDefined();
    expect(within(availabilityCard).getByText('Available version (reported)')).toBeDefined();

    const shown = view.container.textContent ?? '';
    expect(shown).not.toMatch(/newest/i);
    expect(shown).not.toMatch(/upgrade available/i);
    expect(shown).not.toMatch(/up to date/i);
  });

  test('every rich condition shows in core order, raw, with all polarity values and no tone', () => {
    const { container } = renderScreen({
      status: 'ready',
      value: platformReadOf('platform-rich'),
    }).view;
    const list = screen.getByRole('list', { name: 'Conditions' });
    const items = within(list).getAllByRole('listitem');
    expect(items).toHaveLength(5);
    expect(items.map((el) => el.textContent ?? '')).toEqual([
      `ReadyFalseDegradedthe platform Application is DegradedPositive${localDisplay('2023-11-14T19:13:20Z')} · 3 h ago`,
      `SyncedTrueSyncedthe platform Application is SyncedPositive${localDisplay('2023-11-11T22:13:20Z')} · 3 d ago`,
      `UpgradeAvailableFalseUpToDateno newer release on channel stableReported elsewhere${localDisplay('2023-11-14T19:13:20Z')} · 3 h ago`,
      `ReconcileStalledTrueDeadlineExceededthe last reconcile hit its deadlineNegative${localDisplay('2023-11-14T19:13:20Z')} · 3 h ago`,
      `FutureSignalFalseQuietno signalUnknown${localDisplay('2023-11-14T19:13:20Z')} · 3 h ago`,
    ]);
    const readyTs = within(items[0] as HTMLElement).getByText(
      `${localDisplay('2023-11-14T19:13:20Z')} · 3 h ago`,
    );
    expect(readyTs.getAttribute('title')).toContain('UTC: 2023-11-14T19:13:20Z');
    expect(screen.queryByText('Not current')).toBeNull();
    expect(container.querySelectorAll(VERDICT_TONES)).toHaveLength(0);
  });

  test('a rolled-back stack keeps every carried condition, marked, with no count and no tone', () => {
    const { container } = renderScreen({
      status: 'ready',
      value: platformReadOf('platform-legacy-rollback'),
    }).view;
    const list = screen.getByRole('list', { name: 'Conditions' });
    const items = within(list).getAllByRole('listitem');
    expect(items).toHaveLength(6);
    expect(within(list).getAllByText('Not current')).toHaveLength(3);
    expect(items.map((el) => el.textContent ?? '')).toEqual([
      `ReadyTrueHealthythe platform Application is HealthyPositive${localDisplay('2023-11-11T22:13:20Z')} · 3 d ago`,
      `SyncedTrueSyncedthe platform Application is SyncedPositive${localDisplay('2023-11-11T22:13:20Z')} · 3 d ago`,
      `UpgradeAvailableFalseUpToDateno newer release on channel stableReported elsewhere${localDisplay('2023-11-14T19:13:20Z')} · 3 h ago`,
      `BackupHealthyNot currentFalseRunnerOOMKilledthe backup runner was killed at its memory limitReported elsewhere${localDisplay('2023-11-14T19:13:20Z')} · 3 h ago`,
      `BackupRetentionNot currentFalsePruneFailedthe last prune failedReported elsewhere${localDisplay('2023-11-05T22:13:20Z')} · 9 d ago`,
      `ReconcileStalledNot currentTrueDeadlineExceededthe last reconcile hit its deadlineNegative${localDisplay('2023-11-14T19:13:20Z')} · 3 h ago`,
    ]);
    expect(container.querySelectorAll(VERDICT_TONES)).toHaveLength(0);
  });

  test('reported components carry versions and freeze pins, and no health column', () => {
    renderScreen({ status: 'ready', value: platformReadOf('platform-rich') });
    const table = screen.getByRole('table', { name: 'Components' });
    expect(
      within(table)
        .getAllByRole('columnheader')
        .map((header) => header.textContent),
    ).toEqual(['Component', 'Version', 'Frozen at']);
    expect(within(table).getAllByRole('row')).toHaveLength(3);
    expect(rowCells(table, 1)).toEqual(['ingress', '1.11.2', 'Frozen at 1.4.2']);
    expect(rowCells(table, 2)).toEqual(['postgres', '16.2', 'Unpinned']);
    const firstRowCells = within(within(table).getAllByRole('row')[1] as HTMLElement).getAllByRole(
      'cell',
    );
    expect(firstRowCells[0]?.getAttribute('title')).toBe('ingress');
    expect(firstRowCells[1]?.getAttribute('title')).toBe('1.11.2');
    expect(firstRowCells[2]?.getAttribute('title')).toBe('Frozen at 1.4.2');
    expect(within(table).queryByText('Health')).toBeNull();
    expect(within(table).queryByText('Not reported by the operator')).toBeNull();
  });

  test('an unreported components table says so, and the stack defaults read as facts', () => {
    renderScreen({ status: 'ready', value: platformReadOf('platform-stack') });
    expect(within(cardOf('Components')).getByText('Not reported by the operator')).toBeDefined();
    const table = screen.getByRole('table', { name: 'Components' });
    // The absence says itself in the table's own columns; no bare headers are left to read.
    expect(within(table).getAllByRole('row')).toHaveLength(2);
    expect(
      within(table).getByText(
        'No components were reported: the operator named no versions and no overrides are held.',
      ),
    ).toBeDefined();
    expect(rowValueOf('Autoscaling')).toBe('Full (default)');
    expect(rowValueOf('Default environment')).toBe('Unset');
    expect(rowValueOf('Channel')).toBe('stable');
  });

  test('an empty conditions list says so honestly with zero verdict tones', () => {
    const { view } = renderScreen({
      status: 'ready',
      value: variantOf('platform-stack', (stack) => ({
        ...stack,
        view: { ...stack.view, conditions: [] },
      })),
    });
    const card = cardOf('Conditions');
    expect(within(card).getByText('No conditions were carried in this report.')).toBeDefined();
    expect(within(card).queryByRole('list', { name: 'Conditions' })).toBeNull();
    expect(within(card).queryByText('Ready')).toBeNull();
    expect(view.container.querySelectorAll(VERDICT_TONES)).toHaveLength(0);
  });

  test('an empty history says so in its own table, with no more count invented', () => {
    renderScreen({
      status: 'ready',
      value: variantOf('platform-stack', (stack) => ({ ...stack, history: [] })),
    });
    const table = screen.getByRole('table', { name: 'History' });
    expect(within(table).getAllByRole('row')).toHaveLength(2);
    expect(within(table).getByText('No history was carried in this report.')).toBeDefined();
    expect(screen.queryByText(/more/)).toBeNull();
  });

  test('unreported versions keep held overrides visible, and the card says which is which', () => {
    const { view } = renderScreen({
      status: 'ready',
      value: variantOf('platform-stack', (stack) => ({
        ...stack,
        components: {
          versionsReported: false,
          rows: [{ name: 'postgres', version: null, frozenAt: '16.2' }],
        },
      })),
    });
    expect(
      within(cardOf('Components')).getByText(
        'Versions were not reported by the operator; the rows below are the stack’s own overrides',
      ),
    ).toBeDefined();
    const table = screen.getByRole('table', { name: 'Components' });
    expect(within(table).getAllByRole('row')).toHaveLength(2);
    expect(rowCells(table, 1)).toEqual(['postgres', 'Not reported', 'Frozen at 16.2']);
    expect(view.container.querySelectorAll(VERDICT_TONES)).toHaveLength(0);
  });

  test('history shows the first five in core order, the sixth absent, and the more count', () => {
    renderScreen({ status: 'ready', value: platformReadOf('platform-rich') });
    const table = screen.getByRole('table', { name: 'History' });
    expect(within(table).getAllByRole('row')).toHaveLength(6);
    expect(rowCells(table, 1)).toEqual([
      '1.4.2',
      `${localDisplay('2023-11-11T22:13:20Z')} · 3 d ago`,
      'succeeded',
    ]);
    expect(rowCells(table, 2)).toEqual([
      '1.4.1',
      `${localDisplay('2023-11-06T22:13:20Z')} · 8 d ago`,
      'succeeded',
    ]);
    expect(rowCells(table, 3)).toEqual([
      '1.4.0',
      `${localDisplay('2023-11-01T22:13:20Z')} · 13 d ago`,
      'succeeded',
    ]);
    expect(rowCells(table, 4)).toEqual([
      '1.3.7',
      `${localDisplay('2023-10-27T22:13:20Z')} · 18 d ago`,
      'succeeded',
    ]);
    expect(rowCells(table, 5)).toEqual([
      '1.3.6',
      `${localDisplay('2023-10-22T22:13:20Z')} · 23 d ago`,
      'failed',
    ]);
    const firstAppliedCell = within(
      within(table).getAllByRole('row')[1] as HTMLElement,
    ).getAllByRole('cell')[1];
    expect(firstAppliedCell?.getAttribute('title')).toContain('UTC: 2023-11-11T22:13:20Z');
    expect(within(table).queryByText('0.2.9')).toBeNull();
    expect(screen.getByText('… and 1 more')).toBeDefined();
  });

  test('ages follow the supplied clock alone: the same read re-ages when now moves', () => {
    const read = platformReadOf('platform-stack');
    const view = render(
      <PlatformScreen
        target={pack.target}
        now={NOW}
        lastContact={CONTACT}
        actions={actions()}
        read={{ status: 'ready', value: read }}
      />,
    );
    expect(screen.getByText(`${localDisplay('2023-11-14T19:13:20Z')} · 3 h ago`)).toBeDefined();
    expect(within(cardOf('Upstream check')).getByText('3 h ago')).toBeDefined();
    view.rerender(
      <PlatformScreen
        target={pack.target}
        now={LATER}
        lastContact={CONTACT}
        actions={actions()}
        read={{ status: 'ready', value: read }}
      />,
    );
    expect(screen.getByText(`${localDisplay('2023-11-14T19:13:20Z')} · 2 d ago`)).toBeDefined();
    expect(within(cardOf('Upstream check')).getByText('2 d ago')).toBeDefined();
    // The two carried conditions and the 1.4.2 history entry share one instant.
    expect(screen.getAllByText(`${localDisplay('2023-11-11T22:13:20Z')} · 5 d ago`)).toHaveLength(
      3,
    );
    expect(screen.queryByText('3 h ago')).toBeNull();
  });

  test('the page is read-only and shows an injected live control only when one is supplied', async () => {
    const first = render(
      <PlatformScreen
        target={pack.target}
        now={NOW}
        lastContact={CONTACT}
        actions={actions()}
        read={{ status: 'ready', value: platformReadOf('platform-rich') }}
      />,
    );
    expect(first.container.querySelector('.page-actions')).toBeNull();
    const shown = first.container.textContent ?? '';
    expect(shown).not.toContain('Check updates');
    expect(shown).not.toContain('Freeze');
    expect(shown).not.toContain('Rescue');
    // The header names the read-only scope plainly; no internal delivery prose leaks into it.
    expect(screen.getByText(/The page is read-only/).textContent).toBe(
      'What the platform stack reports, as it reports it. The page is read-only: nothing here changes the stack.',
    );
    expect(shown).not.toContain('later slice');
    first.unmount();

    const live = mock();
    const second = render(
      <PlatformScreen
        target={pack.target}
        now={NOW}
        lastContact={CONTACT}
        actions={actions()}
        read={{ status: 'ready', value: platformReadOf('platform-rich') }}
        liveControl={
          <button type="button" onClick={live}>
            Own control
          </button>
        }
      />,
    );
    expect(second.container.querySelector('.page-actions')).not.toBeNull();
    const user = userEvent.setup();
    await user.click(screen.getByRole('button', { name: 'Own control' }));
    expect(live).toHaveBeenCalledTimes(1);
  });

  test('every render and rerender leaves the generated pack byte-identical', () => {
    const before = JSON.stringify(pack);
    const rich = renderScreen({ status: 'ready', value: platformReadOf('platform-rich') });
    rich.view.rerender(
      <PlatformScreen
        target={pack.target}
        now={LATER}
        lastContact={CONTACT}
        actions={rich.acts}
        read={{ status: 'ready', value: platformReadOf('platform-rich') }}
      />,
    );
    rich.view.unmount();
    renderScreen({ status: 'ready', value: platformReadOf('platform-stack') }).view.unmount();
    renderScreen({ status: 'pending' }).view.unmount();
    renderScreen({ status: 'error', error: pack.fence }).view.unmount();
    expect(JSON.stringify(pack)).toBe(before);
  });
});
