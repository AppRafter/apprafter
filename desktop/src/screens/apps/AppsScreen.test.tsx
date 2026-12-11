// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Applications page (WI-1054) against typed literals and the generated H1 access pack:
// the read gates the body exactly as the Overview's status read does — pending, rejected,
// the whole ClusterReach, the honest empty `[]`, and the reached rows in the CLI's own cell
// words, unmeasured never 0. The filters are local facts over the rows the read answered,
// a filtered-out table is never the honest empty, and no action menu or clickable detail
// is advertised (WI-1051 owns it). No IPC anywhere: the screen takes its read as a prop.
import { describe, expect, mock, test } from 'bun:test';
import { fireEvent, render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import type { AppListRow } from '../../ipc/generated/AppListRow';
import type { ClusterReach } from '../../ipc/generated/ClusterReach';
import { H1_ACCESS_FIXTURES } from '../../ipc/generated/fixtures/h1-access';
import type { LiveRead } from '../../ipc/generated/LiveRead';
import type { UiError } from '../../ipc/generated/UiError';
import type { AccessActions, ReadErrorStateProps } from '../access/AccessState';
import { AppsScreen, type AppsScreenProps } from './AppsScreen';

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

/** The demo cluster's three honest health shapes, as the mock's own table carries them. */
const ROWS: AppListRow[] = [
  {
    name: 'web-prod',
    env: 'production',
    destinationNamespace: 'web',
    workloads: 2,
    repo: 'git.example/acme/web',
    sync: 'Synced',
    health: { source: 'bundle', fold: { worst: 'Healthy', worstCount: 2, total: 2, pinned: 0 } },
  },
  {
    name: 'api-prod',
    env: 'production',
    destinationNamespace: 'api',
    workloads: 3,
    repo: 'ssh://git.example/acme/api',
    sync: 'Synced',
    health: { source: 'bundle', fold: { worst: 'Degraded', worstCount: 1, total: 3, pinned: 1 } },
  },
  {
    name: 'docs-prod',
    env: null,
    destinationNamespace: 'docs',
    workloads: null,
    repo: null,
    sync: null,
    health: { source: 'registration', status: null },
  },
];

const reachOf = (id: keyof typeof pack.reaches): ClusterReach => pack.reaches[id];

/** The default read scope (WI-1158) the pages render under unless a test changes it. */
const SCOPE = { project: 'apps', allProjects: false, allManaged: false } as const;
/** The scope changes a test asks for, recorded where the test needs it. */
const noScopeChange = (): void => undefined;

function readOf(report: AppListRow[] | null, reach: ClusterReach = reachOf('reached')) {
  const value: LiveRead<AppListRow[]> = { reach, report, at: pack.at };
  return { status: 'ready', value } as const satisfies AppsScreenProps['read'];
}

function renderApps(read: AppsScreenProps['read'], acts: AccessActions = actions()) {
  return render(
    <AppsScreen
      scope={SCOPE}
      onScopeChange={noScopeChange}
      target="prod-eu"
      lastContact={CONTACT}
      now={NOW}
      actions={acts}
      read={read}
      fetching={false}
      polling={false}
      lastReadAt={pack.at}
      refreshOpen={false}
    />,
  );
}

const theTable = (): HTMLElement => screen.getByRole('table', { name: 'Applications' });

describe('AppsScreen — the read gates the body (B78)', () => {
  test('a pending read that is fetching is the reading panel, not a table', () => {
    render(
      <AppsScreen
        scope={SCOPE}
        onScopeChange={noScopeChange}
        target="prod-eu"
        lastContact={CONTACT}
        now={NOW}
        actions={actions()}
        read={{ status: 'pending' }}
        fetching
        polling
        lastReadAt={null}
        refreshOpen={false}
      />,
    );
    expect(screen.getByRole('heading', { name: 'Reading applications…' })).toBeDefined();
    expect(screen.queryByRole('table')).toBeNull();
  });

  test('truly idle and never read invites the Refresh by name, and claims no read', () => {
    render(
      <AppsScreen
        scope={SCOPE}
        onScopeChange={noScopeChange}
        target="prod-eu"
        lastContact={CONTACT}
        now={NOW}
        actions={actions()}
        read={{ status: 'pending' }}
        fetching={false}
        polling={false}
        lastReadAt={null}
        refreshOpen
      />,
    );
    expect(screen.getByRole('heading', { name: 'Not read yet' })).toBeDefined();
    expect(
      screen.getByText(/The Live switch is paused and this page has read nothing so far/),
    ).toBeDefined();
    expect(screen.queryByRole('table')).toBeNull();
  });

  test('a rejected read is the fence, never dressed up as a reach or a table', () => {
    const error: UiError = pack.fence;
    render(
      <AppsScreen
        scope={SCOPE}
        onScopeChange={noScopeChange}
        target="prod-eu"
        lastContact={CONTACT}
        now={NOW}
        actions={actions()}
        read={{ status: 'error', error }}
        fetching={false}
        polling={false}
        lastReadAt={null}
        refreshOpen={false}
      />,
    );
    expect(screen.getByRole('heading', { name: 'Live reads are off in this build' })).toBeDefined();
    expect(screen.queryByRole('table')).toBeNull();
  });

  test('forbidden (403) is this section could-not-read: its own panel and no table, never no apps', () => {
    const { container } = renderApps(readOf(ROWS, reachOf('unauthorized')));
    expect(
      screen.getByRole('heading', { name: 'prod-eu refused this computer’s credentials' }),
    ).toBeDefined();
    expect(screen.queryByRole('table')).toBeNull();
    expect(container.textContent).not.toContain('web-prod');
  });

  test('an unreachable cluster is its access panel; a failed read is a different one', () => {
    const { unmount } = renderApps(readOf(ROWS, reachOf('unreachable')));
    expect(screen.getByRole('heading', { name: 'Can’t reach prod-eu' })).toBeDefined();
    expect(screen.queryByRole('table')).toBeNull();
    unmount();
    renderApps(readOf(ROWS, reachOf('failed')));
    expect(screen.getByRole('heading', { name: 'Couldn’t read prod-eu' })).toBeDefined();
    expect(screen.queryByRole('table')).toBeNull();
  });

  test('a reached read with no report is an honest gap, never the empty list', () => {
    renderApps(readOf(null));
    expect(screen.getByRole('heading', { name: 'No application list in this read' })).toBeDefined();
    expect(screen.queryByRole('table')).toBeNull();
  });

  test('a healthy empty list is its own state: no rows, no filter row, no access panel', () => {
    const { container } = renderApps(readOf([]));
    expect(
      screen.getByRole('heading', {
        name: "No apprafter-managed Applications in AppProject 'apps'",
      }),
    ).toBeDefined();
    expect(screen.queryByRole('table')).toBeNull();
    expect(container.querySelector('[role="group"][aria-label="Application filters"]')).toBeNull();
    expect(container.textContent).not.toContain('No applications match this filter.');
  });
});

describe('AppsScreen — the header entries are the host’s, advertised only when wired', () => {
  const renderEntries = (
    entries: { onScaffoldProject?: () => void; onValidateManifest?: () => void } = {},
  ) =>
    render(
      <AppsScreen
        scope={SCOPE}
        onScopeChange={noScopeChange}
        target="prod-eu"
        lastContact={CONTACT}
        now={NOW}
        actions={actions()}
        read={readOf(ROWS)}
        fetching={false}
        polling={false}
        lastReadAt={pack.at}
        refreshOpen={false}
        {...entries}
      />,
    );

  test('the scaffold entry (WI-1135) is one button that only opens the host’s mount', async () => {
    const user = userEvent.setup();
    const onScaffoldProject = mock();
    const onValidateManifest = mock();
    renderEntries({ onScaffoldProject, onValidateManifest });
    await user.click(screen.getByRole('button', { name: 'Scaffold project…' }));
    expect(onScaffoldProject).toHaveBeenCalledTimes(1);
    // The button itself writes nothing and starts nothing: the host's mount owns every ask.
    expect(onValidateManifest).not.toHaveBeenCalled();
  });

  test('unwired, no scaffold is advertised anywhere — never a stand-in for the host’s mount', () => {
    renderEntries();
    expect(screen.queryByRole('button', { name: 'Scaffold project…' })).toBeNull();
    expect(screen.queryByRole('button', { name: 'Validate manifest…' })).toBeNull();
  });
});

describe('AppsScreen — the rows, in the CLI’s own cell words', () => {
  test('name, env (base), namespace, workloads (— not 0), sync Unknown, and the health shapes', () => {
    renderApps(readOf(ROWS));
    const table = theTable();
    // The agreeing bundle: the worst word verbatim.
    expect(within(table).getByText('Healthy')).toBeDefined();
    // The fold with a degraded sibling masking a rollback pin: k/n, the pin surfaced.
    expect(within(table).getByText('Degraded 1/3 · 1 pinned').getAttribute('data-tone')).toBe(
      'err',
    );
    // The unsynced registration: no verdict at all is Unknown (health), and so is its sync.
    // Two cells carry the word: the sync cell and the health pill.
    expect(within(table).getAllByText('Unknown').length).toBe(2);
    expect(within(table).getByText('web-prod')).toBeDefined();
    expect(within(table).getByText('api-prod')).toBeDefined();
    expect(within(table).getByText('docs-prod')).toBeDefined();
    expect(within(table).getByText('(base)')).toBeDefined();
    expect(within(table).getByText('—')).toBeDefined();
    // The two notes under the table: HEALTH's own limit, and the unmeasured marker's.
    expect(screen.getByRole('note').textContent).toContain(
      "HEALTH is Argo CD's verdict on each registration's Application CRs",
    );
    expect(screen.getByRole('note').textContent).toContain('It is not zero.');
  });

  test('three registrations: the count line says so; the cluster order is kept', () => {
    renderApps(readOf(ROWS));
    expect(screen.getByText('3 registrations')).toBeDefined();
    const names = ['web-prod', 'api-prod', 'docs-prod'];
    const cells = [...theTable().querySelectorAll('tbody tr td:first-child')].map(
      (cell) => cell.textContent,
    );
    expect(cells).toEqual(names);
  });

  test('no action menu, no clickable detail: the rows carry no button and no menu (WI-1051 owns it)', () => {
    const { container } = renderApps(readOf(ROWS));
    expect(container.querySelector('tbody button')).toBeNull();
    expect(screen.queryByRole('button', { name: 'Actions' })).toBeNull();
    expect(screen.queryByRole('button', { name: 'Restart' })).toBeNull();
    expect(screen.queryByRole('button', { name: 'Roll back' })).toBeNull();
    expect(screen.queryByRole('button', { name: 'Open' })).toBeNull();
  });

  test('the wired open affordance (WI-1058): each named row is a real button carrying its name; a nameless row navigates nowhere', async () => {
    const onOpen = mock();
    const user = userEvent.setup();
    const openPage = render(
      <AppsScreen
        scope={SCOPE}
        onScopeChange={noScopeChange}
        target="prod-eu"
        lastContact={CONTACT}
        now={NOW}
        actions={actions()}
        read={readOf(ROWS)}
        fetching={false}
        polling={false}
        lastReadAt={pack.at}
        refreshOpen={false}
        onOpenRegistration={onOpen}
      />,
    );
    await user.click(screen.getByRole('button', { name: 'web-prod' }));
    expect(onOpen).toHaveBeenCalledWith('web-prod');
    expect(onOpen).toHaveBeenCalledTimes(1);
    openPage.unmount();
    // Still no action menu: the name button is the row's only control, and a null name is
    // the honest `?` — no navigation is advertised for it.
    render(
      <AppsScreen
        scope={SCOPE}
        onScopeChange={noScopeChange}
        target="prod-eu"
        lastContact={CONTACT}
        now={NOW}
        actions={actions()}
        read={readOf([
          {
            name: null,
            env: null,
            destinationNamespace: 'docs',
            workloads: null,
            repo: null,
            sync: null,
            health: { source: 'registration', status: null },
          },
        ])}
        fetching={false}
        polling={false}
        lastReadAt={pack.at}
        refreshOpen={false}
        onOpenRegistration={onOpen}
      />,
    );
    expect(screen.queryByRole('button', { name: '?' })).toBeNull();
    // The nameless row's cells stay the honest `?` — the name's, and (WI-1158's REPO
    // column) the repo's: this row records no repo URL either.
    const cells = within(theTable())
      .getAllByRole('cell')
      .map((cell) => cell.textContent);
    expect(cells.filter((text) => text === '?')).toHaveLength(2);
    expect(screen.queryByRole('button', { name: 'Actions' })).toBeNull();
  });
});

describe('AppsScreen — the local filters are facts over the answered rows', () => {
  test('a name substring narrows; the count line says what is shown', async () => {
    const user = userEvent.setup();
    renderApps(readOf(ROWS));
    await user.type(screen.getByLabelText('Filter by name'), 'api');
    expect(within(theTable()).getByText('api-prod')).toBeDefined();
    expect(within(theTable()).queryByText('web-prod')).toBeNull();
    expect(screen.getByText('1 of 3 shown')).toBeDefined();
  });

  test('a filtered-out table says no match — never the healthy empty and never an access panel', async () => {
    const user = userEvent.setup();
    renderApps(readOf(ROWS));
    await user.type(screen.getByLabelText('Filter by name'), 'zzz');
    expect(screen.getByText('No applications match this filter.')).toBeDefined();
    expect(screen.queryByRole('heading', { name: /No apprafter-managed Applications/ })).toBeNull();
    expect(screen.getByText('0 of 3 shown')).toBeDefined();
  });

  test('the environment dropdown lists the rows’ own environments; (base) is the null env’s word', async () => {
    const user = userEvent.setup();
    renderApps(readOf(ROWS));
    const select = screen.getByRole('combobox', { name: 'Environment' });
    await user.selectOptions(select, 'production');
    expect(within(theTable()).getByText('web-prod')).toBeDefined();
    expect(within(theTable()).getByText('api-prod')).toBeDefined();
    expect(within(theTable()).queryByText('docs-prod')).toBeNull();
    await user.selectOptions(select, '(base)');
    expect(within(theTable()).getByText('docs-prod')).toBeDefined();
    expect(within(theTable()).queryByText('web-prod')).toBeNull();
  });

  test('Pinned segment keeps only bundles carrying a pin; Problems keeps degraded/warn/OutOfSync', async () => {
    const user = userEvent.setup();
    renderApps(readOf(ROWS));
    await user.click(screen.getByRole('radio', { name: 'Pinned' }));
    expect(within(theTable()).getByText('api-prod')).toBeDefined();
    expect(within(theTable()).queryByText('web-prod')).toBeNull();
    expect(within(theTable()).queryByText('docs-prod')).toBeNull();
    expect(screen.getByText('1 of 3 shown')).toBeDefined();

    await user.click(screen.getByRole('radio', { name: 'Problems' }));
    expect(within(theTable()).getByText('api-prod')).toBeDefined();
    expect(within(theTable()).queryByText('web-prod')).toBeNull();
    expect(within(theTable()).queryByText('docs-prod')).toBeNull();
  });

  test('the unmeasured note disappears once no shown row is unmeasured', async () => {
    const user = userEvent.setup();
    renderApps(readOf(ROWS));
    expect(screen.getByRole('note').textContent).toContain('not measured');
    await user.type(screen.getByLabelText('Filter by name'), 'api');
    expect(screen.getByRole('note').textContent).not.toContain('not measured');
  });
});

/** Compile-time witness: ReadErrorStateProps stays the screen's rejection shape. */
type RejectionShape = ReadErrorStateProps['error'];
const _rejectionShape: RejectionShape | undefined = undefined;
void _rejectionShape;

describe('AppsScreen — the read scope (WI-1158)', () => {
  test('the REPO column is visible on the list, each cell the row’s own display fact', () => {
    renderApps(readOf(ROWS));
    expect(screen.getByRole('columnheader', { name: 'Repo' })).toBeDefined();
    expect(within(theTable()).getByText('git.example/acme/web')).toBeDefined();
    expect(within(theTable()).getByText('ssh://git.example/acme/api')).toBeDefined();
    // A row with no recorded repo URL is the honest `?`, never an invented address.
    expect(within(theTable()).getAllByText('?').length).toBeGreaterThan(0);
  });

  test('the scope controls ask the host for exactly the scope they name', async () => {
    const user = userEvent.setup();
    const onScopeChange = mock();
    render(
      <AppsScreen
        scope={SCOPE}
        onScopeChange={onScopeChange}
        target="prod-eu"
        lastContact={CONTACT}
        now={NOW}
        actions={actions()}
        read={readOf(ROWS)}
        fetching={false}
        polling={false}
        lastReadAt={pack.at}
        refreshOpen={false}
      />,
    );
    await user.click(screen.getByRole('button', { name: /Scope:/ }));
    await user.click(screen.getByRole('switch', { name: 'List every AppProject' }));
    expect(onScopeChange).toHaveBeenCalledWith({
      project: 'apps',
      allProjects: true,
      allManaged: false,
    });
    await user.click(screen.getByRole('switch', { name: 'Include unmanaged Applications' }));
    expect(onScopeChange).toHaveBeenCalledWith({
      project: 'apps',
      allProjects: false,
      allManaged: true,
    });
    // Clicking a built-in AppProject preset resets scope cleanly to that project.
    await user.click(screen.getByRole('button', { name: 'platform' }));
    expect(onScopeChange).toHaveBeenLastCalledWith({
      project: 'platform',
      allProjects: false,
      allManaged: false,
    });
    // A custom AppProject is the field's own edit — the host re-scopes, the identity
    // changes, and the page itself makes no call.
    fireEvent.change(screen.getByLabelText('AppProject'), { target: { value: 'ops' } });
    expect(onScopeChange).toHaveBeenLastCalledWith({
      project: 'ops',
      allProjects: false,
      allManaged: false,
    });
  });

  test('the empty state names the scope it asked for; the default words stay byte-for-byte', () => {
    const { unmount: first } = renderApps(readOf([]));
    expect(
      screen.getByText("No apprafter-managed Applications in AppProject 'apps'"),
    ).toBeDefined();
    first();
    render(
      <AppsScreen
        scope={{ project: 'apps', allProjects: true, allManaged: true }}
        onScopeChange={noScopeChange}
        target="prod-eu"
        lastContact={CONTACT}
        now={NOW}
        actions={actions()}
        read={readOf([])}
        fetching={false}
        polling={false}
        lastReadAt={pack.at}
        refreshOpen={false}
      />,
    );
    expect(screen.getByText('No Applications in any AppProject')).toBeDefined();
  });

  test('clicking anywhere on a named row opens the registration, button fires once, and cells expose titles', async () => {
    const onOpenRegistration = mock();
    render(
      <AppsScreen
        scope={SCOPE}
        onScopeChange={noScopeChange}
        target="prod-eu"
        lastContact={CONTACT}
        now={NOW}
        actions={actions()}
        read={readOf(ROWS)}
        fetching={false}
        polling={false}
        lastReadAt={pack.at}
        refreshOpen={false}
        onOpenRegistration={onOpenRegistration}
      />,
    );
    const user = userEvent.setup();

    const row = screen.getByRole('button', { name: 'web-prod' }).closest('tr') as HTMLElement;
    expect(row.getAttribute('data-clickable')).toBe('true');
    const cells = within(row).getAllByRole('cell');
    expect(cells[0]?.getAttribute('title')).toBe('web-prod');
    expect(cells[2]?.getAttribute('title')).toBe('web');
    expect(cells[3]?.getAttribute('title')).toBe('git.example/acme/web');

    await user.click(cells[3] as HTMLElement);
    expect(onOpenRegistration).toHaveBeenCalledTimes(1);
    expect(onOpenRegistration).toHaveBeenCalledWith('web-prod');

    await user.click(screen.getByRole('button', { name: 'web-prod' }));
    expect(onOpenRegistration).toHaveBeenCalledTimes(2);
  });
});
