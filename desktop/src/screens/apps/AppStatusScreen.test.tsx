// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The registration status page (WI-1058) against typed literals: the read gates the body
// exactly as the list page's does — pending, rejected, the whole ClusterReach, a reached
// `missing` — and the found answer's facts are worded with the list's projection, its
// siblings in their three typed shapes, and the carried child read (or its typed why) in
// its own place. Partial child facts stay partial (a refused CR read beside listed pods, a
// refused pod read beside a read CR), a zero-pod list is its own honest zero, and the
// workload picker is the host's wired ask — the buttons name the exact pick they would ask
// with. No IPC anywhere: the screen takes its read as a prop.
import { describe, expect, mock, test } from 'bun:test';
import { render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { useState } from 'react';
import type { AppListRow } from '../../ipc/generated/AppListRow';
import type { ClusterReach } from '../../ipc/generated/ClusterReach';
import type { CrFacts } from '../../ipc/generated/CrFacts';
import { H1_ACCESS_FIXTURES } from '../../ipc/generated/fixtures/h1-access';
import type { LiveRead } from '../../ipc/generated/LiveRead';
import type { NamedRegistration } from '../../ipc/generated/NamedRegistration';
import type { NoOpenRead } from '../../ipc/generated/NoOpenRead';
import type { RegistrationStatus } from '../../ipc/generated/RegistrationStatus';
import type { UiError } from '../../ipc/generated/UiError';
import type { WorkloadRef } from '../../ipc/generated/WorkloadRef';
import type { AppLogsForm } from '../../state/appLogs';
import type { AccessActions } from '../access/AccessState';
import type { AppLogsPanelWiring } from './AppLogsPanel';
import type { AppOpenPanelWiring } from './AppOpenPanel';
import { AppStatusScreen, type AppStatusScreenProps } from './AppStatusScreen';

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

const ROW: AppListRow = {
  name: 'web-prod',
  env: 'production',
  destinationNamespace: 'web',
  workloads: 2,
  repo: 'git.example/acme/web',
  sync: 'Synced',
  health: { source: 'bundle', fold: { worst: 'Healthy', worstCount: 2, total: 2, pinned: 0 } },
};

/** Two distinguishable workloads, one with a namespace, one without. */
const WORKLOADS: WorkloadRef[] = [
  { namespace: 'web', name: 'web' },
  { namespace: null, name: 'web-worker' },
];

/** A found answer: the registration facts, the label, the bundle, and the carried child.
 *  `application` is honoured as given — `null` is the legacy unlabelled case, `undefined`
 *  falls back to the labelled default. The WI-1120 revision facts ride only where given:
 *  an override left out keeps the old answer's shape (the fact is absent, unavailable). */
function found(
  selected: RegistrationStatus['selected'],
  overrides: Partial<{
    row: AppListRow;
    application: string | null;
    workloads: WorkloadRef[];
    siblings: RegistrationStatus['siblings'];
    targetRevision: string;
    syncRevision: string;
  }> = {},
): NamedRegistration {
  return {
    registration: 'found',
    status: {
      row: overrides.row ?? ROW,
      application: 'application' in overrides ? (overrides.application as string | null) : 'web',
      workloads: overrides.workloads ?? WORKLOADS,
      siblings: overrides.siblings ?? { siblings: 'listed', rows: [] },
      ...(overrides.targetRevision !== undefined && {
        targetRevision: overrides.targetRevision,
      }),
      ...(overrides.syncRevision !== undefined && { syncRevision: overrides.syncRevision }),
      selected,
    },
  };
}

function readOf(
  report: NamedRegistration | null,
  reach: ClusterReach = pack.reaches.reached,
): AppStatusScreenProps['read'] {
  const value: LiveRead<NamedRegistration> = { reach, report, at: pack.at };
  return { status: 'ready', value };
}

function renderStatus(
  read: AppStatusScreenProps['read'],
  props: Partial<AppStatusScreenProps> = {},
) {
  return render(
    <AppStatusScreen
      target="prod-eu"
      registration="web-prod"
      workload={null}
      lastContact={CONTACT}
      now={NOW}
      actions={actions()}
      read={read}
      fetching={false}
      polling={false}
      lastReadAt={pack.at}
      refreshOpen={false}
      onBack={mock()}
      onChooseWorkload={mock()}
      {...props}
    />,
  );
}

describe('AppStatusScreen — the read gates the body (B78)', () => {
  test('a pending read that is fetching is the reading panel, named for this registration', () => {
    renderStatus({ status: 'pending' }, { fetching: true, polling: true });
    expect(screen.getByRole('heading', { name: 'Reading web-prod…' })).toBeDefined();
    expect(screen.queryByRole('table')).toBeNull();
  });

  test('truly idle and never read invites the Refresh by name, and claims no read', () => {
    renderStatus({ status: 'pending' }, { refreshOpen: true });
    expect(screen.getByRole('heading', { name: 'Not read yet' })).toBeDefined();
  });

  test('a rejected read is the couldn’t-read panel, never dressed up as a reach', () => {
    const error: UiError = {
      code: null,
      message: 'synthetic refusal',
      help: null,
      causes: [],
      fields: {},
    };
    renderStatus({ status: 'error', error });
    expect(screen.getByRole('heading', { name: 'Couldn’t read prod-eu' })).toBeDefined();
    expect(screen.getByText('synthetic refusal')).toBeDefined();
  });

  test('a non-reached cluster is its access panel: no facts, no table', () => {
    renderStatus(readOf(null, pack.reaches.unreachable));
    expect(screen.getByRole('heading', { name: 'Can’t reach prod-eu' })).toBeDefined();
    expect(screen.queryByRole('table')).toBeNull();
  });

  test('a reached read with no report is an honest gap, never a no-match claim', () => {
    renderStatus(readOf(null));
    expect(
      screen.getByRole('heading', { name: 'No registration status in this read' }),
    ).toBeDefined();
  });

  test('the typed missing answer is its own panel: a reached no-match, no other registration', () => {
    renderStatus(readOf({ registration: 'missing' }));
    expect(screen.getByRole('heading', { name: 'Nothing answers for “web-prod”' })).toBeDefined();
    expect(screen.queryByRole('table')).toBeNull();
  });

  test('Back is a real visible control and calls the host’s back', async () => {
    const onBack = mock();
    const user = userEvent.setup();
    renderStatus(readOf({ registration: 'missing' }), { onBack });
    await user.click(screen.getByRole('button', { name: 'Back to applications' }));
    expect(onBack).toHaveBeenCalledTimes(1);
  });
});

describe('AppStatusScreen — the found answer’s own facts', () => {
  test('the registration row, the label, and the sibling scope in its own words', () => {
    renderStatus(
      readOf(
        found(
          { selected: 'not_asked', why: { why: 'not_synced' } },
          {
            application: null,
            siblings: { siblings: 'unlabelled' },
          },
        ),
      ),
    );
    const facts = screen.getByRole('table', { name: 'Registration facts of web-prod' });
    expect(within(facts).getByText('production')).toBeDefined();
    expect(within(facts).getByText('web')).toBeDefined();
    expect(within(facts).getByText('Healthy')).toBeDefined();
    expect(
      within(facts).getByText('none — a legacy registration (no application label)'),
    ).toBeDefined();
    expect(
      screen.getByText(
        'This registration carries no application label, so it has no sibling scope: nothing else was asked, and nothing is implied.',
      ),
    ).toBeDefined();
  });

  test('the sibling scope’s listed rows are their own table; an empty list is a fact', () => {
    renderStatus(
      readOf({
        registration: 'found',
        status: {
          row: ROW,
          application: 'web',
          workloads: WORKLOADS,
          siblings: {
            siblings: 'listed',
            rows: [{ ...ROW, name: 'web-staging', env: 'staging' }],
          },
          selected: { selected: 'not_asked', why: { why: 'not_synced' } },
        },
      }),
    );
    const siblings = screen.getByRole('table', { name: 'Sibling registrations' });
    expect(within(siblings).getByText('web-staging')).toBeDefined();
    expect(within(siblings).getByText('staging')).toBeDefined();
  });

  test('a refused sibling scope is said beside the primary’s facts, never folded into them', () => {
    renderStatus(
      readOf({
        registration: 'found',
        status: {
          row: ROW,
          application: 'web',
          workloads: WORKLOADS,
          siblings: { siblings: 'unavailable', reason: 'forbidden' },
          selected: { selected: 'not_asked', why: { why: 'not_synced' } },
        },
      }),
    );
    expect(
      screen.getByText(
        'The other registrations of this application could not be read — the account may not read it. The facts above stay as they were read.',
      ),
    ).toBeDefined();
    expect(screen.getByRole('table', { name: 'Registration facts of web-prod' })).toBeDefined();
  });

  test('the workload picker names the exact picks; the ask goes to the host wired here', async () => {
    const onChooseWorkload = mock();
    const user = userEvent.setup();
    renderStatus(
      readOf(
        found({
          selected: 'not_asked',
          why: { why: 'choose_workload', available: ['web', 'web-worker'] },
        }),
      ),
      { onChooseWorkload },
    );
    await user.click(screen.getByRole('button', { name: 'Read web-worker' }));
    expect(onChooseWorkload).toHaveBeenCalledWith('web-worker');
    expect(screen.getByRole('heading', { name: 'Choose a workload' })).toBeDefined();
    // The chooser's why is plain user copy, worded as the typed answer's own.
    expect(
      screen.getByText(
        'This registration deploys 2 workloads. Choose a workload above to see its CR phase and its pods.',
      ),
    ).toBeDefined();
  });

  test('a workload with no resolvable namespace says so, and is still a pick', () => {
    renderStatus(
      readOf(found({ selected: 'not_asked', why: { why: 'choose_workload', available: ['web'] } })),
    );
    expect(screen.getByText('namespace unknown')).toBeDefined();
  });

  test('the carried workload read: the CR phase verbatim and the pods in the kubelet’s words', () => {
    renderStatus(
      readOf(
        found(
          {
            selected: 'read',
            detail: {
              workload: { namespace: 'web', name: 'web' },
              cr: { cr: 'found', phase: 'Ready' },
              pods: {
                kind: 'listed',
                pods: [
                  {
                    name: 'web-7d9f',
                    phase: 'Running',
                    ready: 1,
                    containers: 1,
                    restarts: 0,
                    waiting: null,
                  },
                  {
                    name: 'web-k2vm',
                    phase: null,
                    ready: 0,
                    containers: null,
                    restarts: 4,
                    waiting: 'CrashLoopBackOff',
                  },
                ],
              },
            },
          },
          { row: { ...ROW, name: 'web-prod' } },
        ),
      ),
    );
    expect(screen.getByText('The inner Application CR’s phase: Ready.')).toBeDefined();
    const pods = screen.getByRole('table', { name: 'Pods' });
    expect(within(pods).getByText('web-7d9f')).toBeDefined();
    expect(within(pods).getByText('web-k2vm')).toBeDefined();
    // Readiness out of the kubelet's own denominator; an absent denominator is `?`, never 1.
    expect(within(pods).getByText('1/1')).toBeDefined();
    expect(within(pods).getByText('0/?')).toBeDefined();
    expect(within(pods).getByText('CrashLoopBackOff')).toBeDefined();
    expect(within(pods).getByText('4')).toBeDefined();
    // A phase the kubelet has not written is the unmeasured dash, never an invented word.
    const rows = within(pods).getAllByRole('row');
    expect(rows.length).toBe(3); // header + two pods
  });

  test('a zero-pod list is its own honest zero, never a failure', () => {
    renderStatus(
      readOf(
        found({
          selected: 'read',
          detail: {
            workload: { namespace: 'web', name: 'web-worker' },
            cr: { cr: 'found', phase: 'Ready' },
            pods: { kind: 'listed', pods: [] },
          },
        }),
      ),
    );
    expect(
      screen.getByText(
        'The read succeeded and listed no pods: the workload’s selector matched none.',
      ),
    ).toBeDefined();
  });

  test('a refused pod read is said beside the CR’s facts — partial stays partial', () => {
    renderStatus(
      readOf(
        found({
          selected: 'read',
          detail: {
            workload: { namespace: 'web', name: 'web' },
            cr: { cr: 'found', phase: 'Ready' },
            pods: { kind: 'failed', reason: 'forbidden' },
          },
        }),
      ),
    );
    expect(screen.getByText('The inner Application CR’s phase: Ready.')).toBeDefined();
    expect(
      screen.getByText(
        'The pod read was refused — the account may not read it. The CR’s facts above stand.',
      ),
    ).toBeDefined();
    expect(screen.queryByRole('table', { name: 'Pods' })).toBeNull();
  });

  test('a refused CR read is said beside the pods’ facts; a missing CR is its own fact', () => {
    renderStatus(
      readOf(
        found({
          selected: 'read',
          detail: {
            workload: { namespace: 'web', name: 'web' },
            cr: { cr: 'failed', reason: 'unauthorized' },
            pods: {
              kind: 'listed',
              pods: [
                {
                  name: 'web-7d9f',
                  phase: 'Running',
                  ready: 1,
                  containers: 1,
                  restarts: 0,
                  waiting: null,
                },
              ],
            },
          },
        }),
      ),
    );
    expect(
      screen.getByText(
        'The CR read was refused — the credentials were refused. The pods’ own facts below, if any, are independent of it.',
      ),
    ).toBeDefined();
    expect(screen.getByRole('table', { name: 'Pods' })).toBeDefined();
  });

  test('a missing inner CR says so and never invents a phase', () => {
    renderStatus(
      readOf(
        found({
          selected: 'read',
          detail: {
            workload: { namespace: 'web', name: 'web' },
            cr: { cr: 'missing' },
            pods: { kind: 'listed', pods: [] },
          },
        }),
      ),
    );
    expect(
      screen.getByText(
        'The exact inner Application CR was not found where this workload resolves — it may be unsynced or removed. The pods’ own facts below, if any, are independent of it.',
      ),
    ).toBeDefined();
  });

  test('the bundle’s only reported workload read without an explicit pick says exactly that', () => {
    renderStatus(
      readOf(
        found(
          {
            selected: 'read',
            detail: {
              workload: { namespace: 'web', name: 'web' },
              cr: { cr: 'found', phase: 'Ready' },
              pods: { kind: 'listed', pods: [] },
            },
          },
          { workloads: [{ namespace: 'web', name: 'web' }] },
        ),
      ),
    );
    expect(
      screen.getByRole('heading', {
        name: 'Workload web — the bundle’s only reported workload, read without an explicit pick',
      }),
    ).toBeDefined();
  });

  test('the typed whys of a child read that did not run: unsynced, unknown pick, unknown namespace, wrong identity', () => {
    const unsynced = render(
      <AppStatusScreen
        target="prod-eu"
        registration="docs-prod"
        workload={null}
        lastContact={CONTACT}
        now={NOW}
        actions={actions()}
        read={readOf(
          found(
            { selected: 'not_asked', why: { why: 'not_synced' } },
            {
              row: { ...ROW, name: 'docs-prod', workloads: null },
              application: null,
              workloads: [],
            },
          ),
        )}
        fetching={false}
        polling={false}
        lastReadAt={pack.at}
        refreshOpen={false}
        onBack={mock()}
        onChooseWorkload={mock()}
      />,
    );
    expect(unsynced.getByRole('heading', { name: 'No workload to read yet' })).toBeDefined();
    // Zero reported refs are worded as a report, never as a sync verdict.
    expect(
      unsynced.getByText(
        'No AppRafter workloads were reported for this registration, so there is nothing to pick: no CR was read and no pods were asked for.',
      ),
    ).toBeDefined();
    unsynced.unmount();

    const unknownPick = render(
      <AppStatusScreen
        target="prod-eu"
        registration="web-prod"
        workload="ghost"
        lastContact={CONTACT}
        now={NOW}
        actions={actions()}
        read={readOf(
          found({
            selected: 'not_asked',
            why: { why: 'unknown_workload', asked: 'ghost', available: ['web', 'web-worker'] },
          }),
        )}
        fetching={false}
        polling={false}
        lastReadAt={pack.at}
        refreshOpen={false}
        onBack={mock()}
        onChooseWorkload={mock()}
      />,
    );
    expect(
      unknownPick.getByRole('heading', { name: 'The picked workload is not this registration’s' }),
    ).toBeDefined();
    unknownPick.unmount();

    const noNamespace = render(
      <AppStatusScreen
        target="prod-eu"
        registration="web-prod"
        workload="web-worker"
        lastContact={CONTACT}
        now={NOW}
        actions={actions()}
        read={readOf(
          found({
            selected: 'not_asked',
            why: { why: 'namespace_unknown', name: 'web-worker' },
          }),
        )}
        fetching={false}
        polling={false}
        lastReadAt={pack.at}
        refreshOpen={false}
        onBack={mock()}
        onChooseWorkload={mock()}
      />,
    );
    expect(
      noNamespace.getByRole('heading', {
        name: 'Workload “web-worker” has no resolvable namespace',
      }),
    ).toBeDefined();
    noNamespace.unmount();

    const wrongIdentity = render(
      <AppStatusScreen
        target="prod-eu"
        registration="web-prod"
        workload="web"
        lastContact={CONTACT}
        now={NOW}
        actions={actions()}
        read={readOf(
          found({
            selected: 'not_asked',
            why: { why: 'invalid_identity', name: 'someone-elses', namespace: 'other' },
          }),
        )}
        fetching={false}
        polling={false}
        lastReadAt={pack.at}
        refreshOpen={false}
        onBack={mock()}
        onChooseWorkload={mock()}
      />,
    );
    expect(
      wrongIdentity.getByRole('heading', { name: 'The cluster answered a different identity' }),
    ).toBeDefined();
    wrongIdentity.unmount();
  });

  test('the picked workload’s ask is done: its button says so and does not re-ask', async () => {
    const onChooseWorkload = mock();
    const user = userEvent.setup();
    renderStatus(
      readOf(
        found({
          selected: 'read',
          detail: {
            workload: { namespace: 'web', name: 'web' },
            cr: { cr: 'found', phase: 'Ready' },
            pods: { kind: 'listed', pods: [] },
          },
        }),
      ),
      { workload: 'web', onChooseWorkload },
    );
    const done = screen.getByRole('button', { name: 'Selected: web' });
    expect((done as HTMLButtonElement).disabled).toBe(true);
    await user.click(done);
    expect(onChooseWorkload).not.toHaveBeenCalled();
    // The other pick is still a real ask.
    await user.click(screen.getByRole('button', { name: 'Read web-worker' }));
    expect(onChooseWorkload).toHaveBeenCalledWith('web-worker');
  });
});

describe('AppStatusScreen — the readback’s revision and pin facts (WI-1120)', () => {
  test('the requested Git revision and the synced revision are two rows, kept apart; absent is unmeasured', () => {
    renderStatus(
      readOf(
        found({ selected: 'not_requested' }, { targetRevision: 'main', syncRevision: 'abc123' }),
      ),
    );
    const facts = screen.getByRole('table', { name: 'Registration facts of web-prod' });
    expect(within(facts).getByText('main')).toBeDefined();
    expect(within(facts).getByText('abc123')).toBeDefined();
    expect(
      screen.getByText(
        'The requested Git revision is what this registration asks for; the synced revision is what Argo CD last applied. Neither proves the other.',
      ),
    ).toBeDefined();
  });

  test('an old answer without the revision facts shows the unmeasured dash, never a verdict', () => {
    renderStatus(readOf(found({ selected: 'not_requested' })));
    const facts = screen.getByRole('table', { name: 'Registration facts of web-prod' });
    const rows = within(facts).getAllByRole('row');
    // The two new rows are there and both read the unmeasured dash.
    expect(
      rows.some((row) => row.textContent === 'Requested Git revision—'),
      JSON.stringify(rows.map((row) => row.textContent)),
    ).toBe(true);
    expect(
      rows.some((row) => row.textContent === 'Synced revision—'),
      JSON.stringify(rows.map((row) => row.textContent)),
    ).toBe(true);
  });

  test('a pinned CR names the pin reference and the tracked tag beside the resolved digest', () => {
    renderStatus(
      readOf(
        found({
          selected: 'read',
          detail: {
            workload: { namespace: 'web', name: 'web' },
            cr: {
              cr: 'found',
              phase: 'Ready',
              pin: { pin: 'pinned', reference: 'ghcr.io/acme/web@sha256:abc' },
              image: {
                tag: 'ghcr.io/acme/web:live',
                resolved: 'ghcr.io/acme/web@sha256:abc',
              },
            },
            pods: { kind: 'listed', pods: [] },
          },
        }),
      ),
    );
    expect(
      screen.getByText(
        'The workload CR is pinned to ghcr.io/acme/web@sha256:abc (its image-pin annotation).',
      ),
    ).toBeDefined();
    expect(
      screen.getByText(
        'The CR tracks ghcr.io/acme/web:live, resolved to ghcr.io/acme/web@sha256:abc.',
      ),
    ).toBeDefined();
  });

  test('a measured no pin is said, a malformed annotation and an old answer stay unavailable', () => {
    // Measured absence: the CR answered whole without the annotation.
    renderStatus(
      readOf(
        found({
          selected: 'read',
          detail: {
            workload: { namespace: 'web', name: 'web' },
            cr: { cr: 'found', phase: 'Ready', pin: { pin: 'not_pinned' } },
            pods: { kind: 'listed', pods: [] },
          },
        }),
      ),
    );
    expect(
      screen.getByText(
        'The workload CR was read whole and carries no image-pin annotation: it is not pinned.',
      ),
    ).toBeDefined();
    // No image facts reported: no image line at all.
    expect(screen.queryByText(/The CR tracks /)).toBeNull();
  });

  test('a malformed pin annotation is unavailable, never “not pinned”', () => {
    renderStatus(
      readOf(
        found({
          selected: 'read',
          detail: {
            workload: { namespace: 'web', name: 'web' },
            cr: { cr: 'found', phase: 'Ready', pin: { pin: 'malformed' } },
            pods: { kind: 'listed', pods: [] },
          },
        }),
      ),
    );
    expect(
      screen.getByText(
        'The CR’s image-pin annotation is not a readable image reference, so the pin state is unavailable.',
      ),
    ).toBeDefined();
  });

  test('an old CR answer without pin facts says so, never a pin verdict', () => {
    renderStatus(
      readOf(
        found({
          selected: 'read',
          detail: {
            workload: { namespace: 'web', name: 'web' },
            // The pre-WI-1120 shape: no pin field on the wire at all.
            cr: { cr: 'found', phase: 'Ready' },
            pods: { kind: 'listed', pods: [] },
          },
        }),
      ),
    );
    expect(
      screen.getByText('The read carried no pin facts, so the pin state is unavailable.'),
    ).toBeDefined();
  });
});

describe('AppStatusScreen — the Remove choices before the review (WI-1098)', () => {
  /** The label is real and distinct from any hyphen split of `web-prod`: a scope widened by
   *  name could only ever answer `web`, never `acme-web`. */
  const LABELLED = { application: 'acme-web' };

  /** The read carried a child workload with its own distinct name, read and shown. */
  const withReadWorkload = () =>
    found(
      {
        selected: 'read',
        detail: {
          workload: { namespace: 'web', name: 'web-worker' },
          cr: { cr: 'found', phase: 'Ready' },
          pods: { kind: 'listed', pods: [] },
        },
      },
      LABELLED,
    );

  test('with no review handler wired there is no Remove action anywhere', () => {
    renderStatus(readOf(withReadWorkload()));
    expect(screen.queryByRole('button', { name: 'Remove…' })).toBeNull();
    expect(screen.queryByRole('heading', { name: 'Remove' })).toBeNull();
  });

  test('no Remove action on a reached missing answer, nor on a refused reach', () => {
    const wired: AppStatusScreenProps['remove'] = { onReview: mock() };
    const missing = render(
      <AppStatusScreen
        target="prod-eu"
        registration="web-prod"
        workload={null}
        lastContact={CONTACT}
        now={NOW}
        actions={actions()}
        read={readOf({ registration: 'missing' })}
        fetching={false}
        polling={false}
        lastReadAt={pack.at}
        refreshOpen={false}
        onBack={mock()}
        onChooseWorkload={mock()}
        remove={wired}
      />,
    );
    expect(missing.queryByRole('button', { name: 'Remove…' })).toBeNull();
    missing.unmount();
    const unreachable = render(
      <AppStatusScreen
        target="prod-eu"
        registration="web-prod"
        workload={null}
        lastContact={CONTACT}
        now={NOW}
        actions={actions()}
        read={readOf(null, pack.reaches.unreachable)}
        fetching={false}
        polling={false}
        lastReadAt={pack.at}
        refreshOpen={false}
        onBack={mock()}
        onChooseWorkload={mock()}
        remove={wired}
      />,
    );
    expect(unreachable.queryByRole('button', { name: 'Remove…' })).toBeNull();
    unreachable.unmount();
  });

  test('choose the group and keep-data on a registration with a read workload: the port is asked once, with the choices and never the workload', async () => {
    const onReview = mock();
    const user = userEvent.setup();
    renderStatus(readOf(withReadWorkload()), {
      workload: 'web-worker',
      remove: { onReview },
    });
    // The page really is a current, found registration with the picked child workload's own
    // read — a selection this ask must never confuse with the remove target.
    expect(screen.getByRole('heading', { name: 'Workload web-worker' })).toBeDefined();
    await user.click(screen.getByRole('button', { name: 'Remove…' }));
    const dialog = screen.getByRole('dialog', { name: 'Remove web-prod' });
    // The group scope is offered by the real label alone — acme-web, not a name split.
    await user.click(
      within(dialog).getByRole('radio', { name: 'All registrations of application acme-web' }),
    );
    await user.click(
      within(dialog).getByRole('radio', { name: 'Keep the synced resources (--keep-data)' }),
    );
    await user.click(within(dialog).getByRole('button', { name: 'Review removal' }));
    expect(onReview).toHaveBeenCalledTimes(1);
    expect(onReview).toHaveBeenCalledWith({
      registration: 'web-prod',
      scope: { scope: 'logical_group', application: 'acme-web' },
      keepData: true,
    });
    // Handed over: the dialog is gone, and the owner — not this page — reviews next.
    expect(screen.queryByRole('dialog', { name: 'Remove web-prod' })).toBeNull();
    expect(onReview).not.toHaveBeenCalledWith(
      expect.objectContaining({ workload: expect.anything() }),
    );
  });

  test('the default ask is exactly this registration with cascading cleanup', async () => {
    const onReview = mock();
    const user = userEvent.setup();
    renderStatus(readOf(withReadWorkload()), { remove: { onReview } });
    await user.click(screen.getByRole('button', { name: 'Remove…' }));
    const dialog = screen.getByRole('dialog', { name: 'Remove web-prod' });
    expect(
      (
        within(dialog).getByRole('radio', {
          name: 'Only this registration (web-prod)',
        }) as HTMLInputElement
      ).checked,
    ).toBe(true);
    await user.click(within(dialog).getByRole('button', { name: 'Review removal' }));
    expect(onReview).toHaveBeenCalledTimes(1);
    expect(onReview).toHaveBeenCalledWith({
      registration: 'web-prod',
      scope: { scope: 'exact_registration', registration: 'web-prod' },
      keepData: false,
    });
  });

  test('Cancel and Esc close the dialog and ask for nothing', async () => {
    const onReview = mock();
    const user = userEvent.setup();
    renderStatus(readOf(withReadWorkload()), { remove: { onReview } });
    await user.click(screen.getByRole('button', { name: 'Remove…' }));
    await user.click(screen.getByRole('button', { name: 'Cancel' }));
    expect(onReview).not.toHaveBeenCalled();
    expect(screen.queryByRole('dialog', { name: 'Remove web-prod' })).toBeNull();
    await user.click(screen.getByRole('button', { name: 'Remove…' }));
    await user.keyboard('{Escape}');
    expect(onReview).not.toHaveBeenCalled();
    expect(screen.queryByRole('dialog', { name: 'Remove web-prod' })).toBeNull();
  });

  test('the copy differentiates the two retention arms and asks for a review, not a deletion', async () => {
    const user = userEvent.setup();
    renderStatus(readOf(withReadWorkload()), { remove: { onReview: mock() } });
    await user.click(screen.getByRole('button', { name: 'Remove…' }));
    const dialog = screen.getByRole('dialog', { name: 'Remove web-prod' });
    expect(
      within(dialog).getByText(
        'Ask Argo CD to clean up the workloads and other resources it synced.',
      ),
    ).toBeDefined();
    expect(
      within(dialog).getByText(
        'Remove the registration without asking Argo CD to prune its workloads or other synced resources.',
      ),
    ).toBeDefined();
    expect(within(dialog).getByRole('button', { name: 'Review removal' })).toBeDefined();
    expect(within(dialog).queryByRole('button', { name: 'Remove' })).toBeNull();
    expect(within(dialog).queryByRole('button', { name: 'Delete' })).toBeNull();
  });

  test.each([null, ''])(
    'a row without a group name (%p) can ask only for itself',
    async (label) => {
      const onReview = mock();
      const user = userEvent.setup();
      renderStatus(
        readOf(
          found(
            {
              selected: 'read',
              detail: {
                workload: { namespace: 'web', name: 'web-worker' },
                cr: { cr: 'found', phase: 'Ready' },
                pods: { kind: 'listed', pods: [] },
              },
            },
            { application: label },
          ),
        ),
        { remove: { onReview } },
      );
      await user.click(screen.getByRole('button', { name: 'Remove…' }));
      const dialog = screen.getByRole('dialog', { name: 'Remove web-prod' });
      expect(
        within(dialog).getByText(
          'This registration carries no application label, so the review can address it only exactly, by its own name — there is no logical group to ask for.',
        ),
      ).toBeDefined();
      expect(within(dialog).queryByRole('radio', { name: /whole application/ })).toBeNull();
      await user.click(within(dialog).getByRole('button', { name: 'Review removal' }));
      expect(onReview).toHaveBeenCalledTimes(1);
      expect(onReview).toHaveBeenCalledWith({
        registration: 'web-prod',
        scope: { scope: 'exact_registration', registration: 'web-prod' },
        keepData: false,
      });
    },
  );
});

describe('AppStatusScreen — the Restart choices before the review (WI-1107)', () => {
  /** The registration's own name differs from every workload it deploys: a restart ask that
   *  derived a workload from the name could only ever answer wrong, so the asks below must
   *  carry the read's own workload names. */
  const RESTART_WORKLOADS: WorkloadRef[] = [
    { namespace: 'web', name: 'web' },
    { namespace: 'web', name: 'web-worker' },
  ];

  /** A found answer with the given pick actually carried and read, over the given bundle. */
  const withPick = (
    pick: string,
    workloads: WorkloadRef[] = RESTART_WORKLOADS,
  ): NamedRegistration =>
    found(
      {
        selected: 'read',
        detail: {
          workload: { namespace: 'web', name: pick },
          cr: { cr: 'found', phase: 'Ready' },
          pods: { kind: 'listed', pods: [] },
        },
      },
      { workloads },
    );

  test('without a real callback wired there is no restart control anywhere', () => {
    renderStatus(readOf(withPick('web-worker')));
    expect(screen.queryByRole('heading', { name: 'Restart' })).toBeNull();
    expect(screen.queryByRole('button', { name: /^Restart/ })).toBeNull();
  });

  test('missing, unreachable, and no-report answers show no actionable restart even wired', () => {
    const wired: AppStatusScreenProps['restart'] = { onReview: mock() };
    const answers: AppStatusScreenProps['read'][] = [
      readOf({ registration: 'missing' }),
      readOf(null, pack.reaches.unreachable),
      readOf(null),
    ];
    for (const read of answers) {
      const view = render(
        <AppStatusScreen
          target="prod-eu"
          registration="web-prod"
          workload="web-worker"
          lastContact={CONTACT}
          now={NOW}
          actions={actions()}
          read={read}
          fetching={false}
          polling={false}
          lastReadAt={pack.at}
          refreshOpen={false}
          onBack={mock()}
          onChooseWorkload={mock()}
          restart={wired}
        />,
      );
      expect(view.queryByRole('heading', { name: 'Restart' })).toBeNull();
      expect(view.queryByRole('button', { name: /^Restart/ })).toBeNull();
      view.unmount();
    }
  });

  test('the picked workload asks once, exactly itself — never a broader choice', async () => {
    const onReview = mock();
    const user = userEvent.setup();
    renderStatus(readOf(withPick('web-worker')), {
      workload: 'web-worker',
      restart: { onReview },
    });
    await user.click(screen.getByRole('button', { name: 'Restart this workload…' }));
    expect(onReview).toHaveBeenCalledTimes(1);
    expect(onReview).toHaveBeenCalledWith({
      registration: 'web-prod',
      scope: { scope: 'one', workload: 'web-worker' },
    });
    // Exactly the identity above: no namespace, no uid, no replicas, no target, no wider scope.
    expect(onReview).not.toHaveBeenCalledWith(
      expect.objectContaining({
        namespace: expect.anything(),
        uid: expect.anything(),
        replicas: expect.anything(),
      }),
    );
    expect(onReview).not.toHaveBeenCalledWith({
      registration: 'web-prod',
      scope: { scope: 'every' },
    });
  });

  test('the whole-registration ask is deliberate: its own explicit button, once', async () => {
    const onReview = mock();
    const user = userEvent.setup();
    renderStatus(readOf(withPick('web')), { workload: 'web', restart: { onReview } });
    expect(screen.getByRole('button', { name: 'Restart this workload…' })).toBeDefined();
    await user.click(screen.getByRole('button', { name: 'Restart all workloads…' }));
    expect(onReview).toHaveBeenCalledTimes(1);
    expect(onReview).toHaveBeenCalledWith({
      registration: 'web-prod',
      scope: { scope: 'every' },
    });
  });

  test('no pick yet: the whole bundle is the only ask, and it stays explicit', async () => {
    const onReview = mock();
    const user = userEvent.setup();
    renderStatus(
      readOf(
        found(
          { selected: 'not_asked', why: { why: 'not_synced' } },
          {
            workloads: RESTART_WORKLOADS,
          },
        ),
      ),
      { restart: { onReview } },
    );
    expect(screen.queryByRole('button', { name: 'Restart this workload…' })).toBeNull();
    await user.click(screen.getByRole('button', { name: 'Restart all workloads…' }));
    expect(onReview).toHaveBeenCalledTimes(1);
    expect(onReview).toHaveBeenCalledWith({
      registration: 'web-prod',
      scope: { scope: 'every' },
    });
  });

  test.each([
    { name: 'the picked one', picked: 'web-worker' as const, pick: 'web-worker' },
    { name: 'no pick', picked: null, pick: null },
  ])(
    'a single-workload bundle offers one unambiguous action ($name), no duplicate pair',
    async ({ picked, pick }) => {
      const onReview = mock();
      const user = userEvent.setup();
      renderStatus(
        readOf(
          picked === null
            ? found(
                { selected: 'not_asked', why: { why: 'not_synced' } },
                {
                  workloads: [{ namespace: 'web', name: 'web-worker' }],
                },
              )
            : withPick(picked, [{ namespace: 'web', name: 'web-worker' }]),
        ),
        { workload: pick, restart: { onReview } },
      );
      const buttons = screen.getAllByRole('button', { name: /^Restart/ });
      expect(buttons.length).toBe(1);
      await user.click(buttons[0] as HTMLElement);
      expect(onReview).toHaveBeenCalledTimes(1);
      expect(onReview).toHaveBeenCalledWith(
        picked === null
          ? { registration: 'web-prod', scope: { scope: 'every' } }
          : { registration: 'web-prod', scope: { scope: 'one', workload: picked } },
      );
    },
  );

  test('a stale pick is never defaulted to all: an unknown pick shows no restart control', () => {
    renderStatus(
      readOf(
        found({
          selected: 'not_asked',
          why: { why: 'unknown_workload', asked: 'ghost', available: ['web', 'web-worker'] },
        }),
      ),
      { workload: 'ghost', restart: { onReview: mock() } },
    );
    expect(screen.queryByRole('heading', { name: 'Restart' })).toBeNull();
    expect(screen.queryByRole('button', { name: /^Restart/ })).toBeNull();
  });

  test('no usable workloads reported — no restart control even with wiring', () => {
    renderStatus(
      readOf(
        found(
          { selected: 'not_asked', why: { why: 'not_synced' } },
          {
            workloads: [],
          },
        ),
      ),
      { restart: { onReview: mock() } },
    );
    expect(screen.queryByRole('heading', { name: 'Restart' })).toBeNull();
    expect(screen.queryByRole('button', { name: /^Restart/ })).toBeNull();
  });
});

describe('AppStatusScreen — the Rollback choices before the review (WI-1113)', () => {
  /** The registration's own name differs from every workload it deploys: a rollback ask that
   *  derived a workload from the name could only ever answer wrong, so the asks below must
   *  carry the read's own workload names — and the whole-registration asks must carry none. */
  const ROLLBACK_WORKLOADS: WorkloadRef[] = [
    { namespace: 'web', name: 'web' },
    { namespace: 'web', name: 'web-worker' },
  ];
  const DIGEST = `sha256:${'a'.repeat(64)}`;

  /** A found answer with the given pick actually carried and read, over the given bundle. */
  const withPick = (
    pick: string,
    workloads: WorkloadRef[] = ROLLBACK_WORKLOADS,
  ): NamedRegistration =>
    found(
      {
        selected: 'read',
        detail: {
          workload: { namespace: 'web', name: pick },
          cr: { cr: 'found', phase: 'Ready' },
          pods: { kind: 'listed', pods: [] },
        },
      },
      { workloads },
    );

  test('without a real callback wired there is no rollback control anywhere', () => {
    renderStatus(readOf(withPick('web-worker')));
    expect(screen.queryByRole('heading', { name: 'Roll back' })).toBeNull();
    expect(screen.queryByRole('button', { name: 'Roll back…' })).toBeNull();
  });

  test('missing, unreachable, and no-report answers show no rollback even wired', () => {
    const wired: AppStatusScreenProps['rollback'] = { onReview: mock() };
    const answers: AppStatusScreenProps['read'][] = [
      readOf({ registration: 'missing' }),
      readOf(null, pack.reaches.unreachable),
      readOf(null),
    ];
    for (const read of answers) {
      const view = render(
        <AppStatusScreen
          target="prod-eu"
          registration="web-prod"
          workload="web"
          lastContact={CONTACT}
          now={NOW}
          actions={actions()}
          read={read}
          fetching={false}
          polling={false}
          lastReadAt={pack.at}
          refreshOpen={false}
          onBack={mock()}
          onChooseWorkload={mock()}
          rollback={wired}
        />,
      );
      expect(view.queryByRole('heading', { name: 'Roll back' })).toBeNull();
      expect(view.queryByRole('button', { name: 'Roll back…' })).toBeNull();
      view.unmount();
    }
  });

  test('the defaults are the whole registration to its previous state, handed over once', async () => {
    const onReview = mock();
    const user = userEvent.setup();
    renderStatus(readOf(withPick('web')), { workload: 'web', rollback: { onReview } });
    await user.click(screen.getByRole('button', { name: 'Roll back…' }));
    const dialog = screen.getByRole('dialog', { name: 'Roll back web-prod' });
    expect(
      (
        within(dialog).getByRole('radio', {
          name: 'The whole registration (web-prod)',
        }) as HTMLInputElement
      ).checked,
    ).toBe(true);
    expect(
      (
        within(dialog).getByRole('radio', {
          name: 'The previous state (no revision given)',
        }) as HTMLInputElement
      ).checked,
    ).toBe(true);
    await user.click(within(dialog).getByRole('button', { name: 'Review rollback' }));
    expect(onReview).toHaveBeenCalledTimes(1);
    expect(onReview).toHaveBeenCalledWith({
      registration: 'web-prod',
      scope: { scope: 'registration' },
      target: { to: 'previous' },
    });
    // Handed over: the dialog is gone, and the owner — not this page — reviews next.
    expect(screen.queryByRole('dialog', { name: 'Roll back web-prod' })).toBeNull();
  });

  test('an explicit Git revision for the whole registration names the registration, never a workload', async () => {
    const onReview = mock();
    const user = userEvent.setup();
    renderStatus(readOf(withPick('web')), { workload: 'web', rollback: { onReview } });
    await user.click(screen.getByRole('button', { name: 'Roll back…' }));
    const dialog = screen.getByRole('dialog', { name: 'Roll back web-prod' });
    await user.click(
      within(dialog).getByRole('radio', { name: 'A specific revision or image digest' }),
    );
    await user.type(within(dialog).getByLabelText('Revision or digest'), 'v1.2.3');
    await user.click(within(dialog).getByRole('button', { name: 'Review rollback' }));
    expect(onReview).toHaveBeenCalledTimes(1);
    expect(onReview).toHaveBeenCalledWith({
      registration: 'web-prod',
      scope: { scope: 'registration' },
      target: { to: 'explicit', value: 'v1.2.3' },
    });
    // Exactly the identity above: no workload, no namespace, no computed image reference.
    expect(onReview).not.toHaveBeenCalledWith(
      expect.objectContaining({
        scope: { scope: 'workload', workload: expect.anything() },
      }),
    );
  });

  test('previous for a selected workload: the ask names that exact workload', async () => {
    const onReview = mock();
    const user = userEvent.setup();
    renderStatus(readOf(withPick('web-worker')), {
      workload: 'web-worker',
      rollback: { onReview },
    });
    await user.click(screen.getByRole('button', { name: 'Roll back…' }));
    const dialog = screen.getByRole('dialog', { name: 'Roll back web-prod' });
    await user.click(within(dialog).getByRole('radio', { name: 'Only workload web-worker' }));
    await user.click(within(dialog).getByRole('button', { name: 'Review rollback' }));
    expect(onReview).toHaveBeenCalledTimes(1);
    expect(onReview).toHaveBeenCalledWith({
      registration: 'web-prod',
      scope: { scope: 'workload', workload: 'web-worker' },
      target: { to: 'previous' },
    });
  });

  test('an explicit digest in a bundle pins exactly the selected workload', async () => {
    const onReview = mock();
    const user = userEvent.setup();
    renderStatus(readOf(withPick('web')), { workload: 'web', rollback: { onReview } });
    await user.click(screen.getByRole('button', { name: 'Roll back…' }));
    const dialog = screen.getByRole('dialog', { name: 'Roll back web-prod' });
    await user.click(within(dialog).getByRole('radio', { name: 'Only workload web' }));
    await user.click(
      within(dialog).getByRole('radio', { name: 'A specific revision or image digest' }),
    );
    await user.type(within(dialog).getByLabelText('Revision or digest'), DIGEST);
    await user.click(within(dialog).getByRole('button', { name: 'Review rollback' }));
    expect(onReview).toHaveBeenCalledTimes(1);
    expect(onReview).toHaveBeenCalledWith({
      registration: 'web-prod',
      scope: { scope: 'workload', workload: 'web' },
      target: { to: 'explicit', value: DIGEST },
    });
    // The digest rides as typed — never widened to the registration, never rewritten into
    // a composed image reference.
    expect(onReview).not.toHaveBeenCalledWith({
      registration: 'web-prod',
      scope: { scope: 'registration' },
      target: { to: 'explicit', value: DIGEST },
    });
  });

  test('a blank explicit value is no submission at all — never the previous state', async () => {
    const onReview = mock();
    const user = userEvent.setup();
    renderStatus(readOf(withPick('web')), { workload: 'web', rollback: { onReview } });
    await user.click(screen.getByRole('button', { name: 'Roll back…' }));
    const dialog = screen.getByRole('dialog', { name: 'Roll back web-prod' });
    await user.click(
      within(dialog).getByRole('radio', { name: 'A specific revision or image digest' }),
    );
    await user.type(within(dialog).getByLabelText('Revision or digest'), '   ');
    expect(within(dialog).getByText(/never read as the previous state/)).toBeDefined();
    const review = within(dialog).getByRole('button', { name: 'Review rollback' });
    expect((review as HTMLButtonElement).disabled).toBe(true);
    await user.click(review);
    expect(onReview).not.toHaveBeenCalled();
    expect(screen.queryByRole('dialog', { name: 'Roll back web-prod' })).not.toBeNull();
  });

  test('a malformed digest cannot become a Git revision; a canonical digest can address a single-workload registration', async () => {
    const onReview = mock();
    const user = userEvent.setup();
    renderStatus(readOf(withPick('web', [{ name: 'web', namespace: 'web' }])), {
      workload: 'web',
      rollback: { onReview },
    });
    await user.click(screen.getByRole('button', { name: 'Roll back…' }));
    const dialog = within(screen.getByRole('dialog', { name: 'Roll back web-prod' }));
    await user.click(dialog.getByRole('radio', { name: 'A specific revision or image digest' }));
    const input = dialog.getByLabelText('Revision or digest');
    await user.type(input, 'sha256:xyz');
    const review = dialog.getByRole('button', { name: 'Review rollback' });
    expect((review as HTMLButtonElement).disabled).toBe(true);
    expect(dialog.getByText(/A Git revision cannot contain a colon/)).toBeDefined();
    await user.click(review);
    expect(onReview).not.toHaveBeenCalled();
    await user.clear(input);
    await user.type(input, DIGEST);
    await user.click(review);
    expect(onReview).toHaveBeenCalledTimes(1);
    expect(onReview).toHaveBeenCalledWith({
      registration: 'web-prod',
      scope: { scope: 'registration' },
      target: { to: 'explicit', value: DIGEST },
    });
  });

  test('a Git revision beside a selected workload is refused in words, never silently widened', async () => {
    const onReview = mock();
    const user = userEvent.setup();
    renderStatus(readOf(withPick('web-worker')), {
      workload: 'web-worker',
      rollback: { onReview },
    });
    await user.click(screen.getByRole('button', { name: 'Roll back…' }));
    const dialog = screen.getByRole('dialog', { name: 'Roll back web-prod' });
    await user.click(within(dialog).getByRole('radio', { name: 'Only workload web-worker' }));
    await user.click(
      within(dialog).getByRole('radio', { name: 'A specific revision or image digest' }),
    );
    await user.type(within(dialog).getByLabelText('Revision or digest'), 'v1.2.3');
    expect(
      within(dialog).getByText(/it cannot be asked for workload “web-worker” alone/),
    ).toBeDefined();
    const review = within(dialog).getByRole('button', { name: 'Review rollback' });
    expect((review as HTMLButtonElement).disabled).toBe(true);
    await user.click(review);
    // Never a request — and in particular never the silent whole-registration widening.
    expect(onReview).not.toHaveBeenCalled();
  });

  test('a whole-registration digest over a multi-workload bundle is refused: one pin needs its workload', async () => {
    const onReview = mock();
    const user = userEvent.setup();
    renderStatus(readOf(withPick('web')), { workload: 'web', rollback: { onReview } });
    await user.click(screen.getByRole('button', { name: 'Roll back…' }));
    const dialog = screen.getByRole('dialog', { name: 'Roll back web-prod' });
    await user.click(
      within(dialog).getByRole('radio', { name: 'A specific revision or image digest' }),
    );
    await user.type(within(dialog).getByLabelText('Revision or digest'), DIGEST);
    expect(within(dialog).getByText(/A digest pins exactly one workload/)).toBeDefined();
    const review = within(dialog).getByRole('button', { name: 'Review rollback' });
    expect((review as HTMLButtonElement).disabled).toBe(true);
    await user.click(review);
    expect(onReview).not.toHaveBeenCalled();
  });

  test('a chosen workload the refreshed facts drop is never submitted as the whole registration', async () => {
    const onReview = mock();
    const user = userEvent.setup();
    const view = renderStatus(readOf(withPick('web')), { workload: 'web', rollback: { onReview } });
    await user.click(screen.getByRole('button', { name: 'Roll back…' }));
    let dialog = screen.getByRole('dialog', { name: 'Roll back web-prod' });
    await user.click(within(dialog).getByRole('radio', { name: 'Only workload web-worker' }));
    // A refresh whose bundle no longer carries web-worker — the dialog's own choice went
    // stale, and submitting it as anything (least of all the whole registration) must refuse.
    view.rerender(
      <AppStatusScreen
        target="prod-eu"
        registration="web-prod"
        workload="web"
        lastContact={CONTACT}
        now={NOW}
        actions={actions()}
        read={readOf(withPick('web', [{ namespace: 'web', name: 'web' }]))}
        fetching={false}
        polling={false}
        lastReadAt={pack.at}
        refreshOpen={false}
        onBack={mock()}
        onChooseWorkload={mock()}
        rollback={{ onReview }}
      />,
    );
    dialog = screen.getByRole('dialog', { name: 'Roll back web-prod' });
    expect(
      within(dialog).getByText(/silently widen the ask to the whole registration/),
    ).toBeDefined();
    const review = within(dialog).getByRole('button', { name: 'Review rollback' });
    expect((review as HTMLButtonElement).disabled).toBe(true);
    await user.click(review);
    expect(onReview).not.toHaveBeenCalled();
  });

  test('Cancel and Esc close the dialog and ask for nothing', async () => {
    const onReview = mock();
    const user = userEvent.setup();
    renderStatus(readOf(withPick('web')), { workload: 'web', rollback: { onReview } });
    await user.click(screen.getByRole('button', { name: 'Roll back…' }));
    await user.click(screen.getByRole('button', { name: 'Cancel' }));
    expect(onReview).not.toHaveBeenCalled();
    expect(screen.queryByRole('dialog', { name: 'Roll back web-prod' })).toBeNull();
    await user.click(screen.getByRole('button', { name: 'Roll back…' }));
    await user.keyboard('{Escape}');
    expect(onReview).not.toHaveBeenCalled();
    expect(screen.queryByRole('dialog', { name: 'Roll back web-prod' })).toBeNull();
  });

  test('a stale pick is never widened: an unknown pick shows no rollback control', () => {
    renderStatus(
      readOf(
        found({
          selected: 'not_asked',
          why: { why: 'unknown_workload', asked: 'ghost', available: ['web', 'web-worker'] },
        }),
      ),
      { workload: 'ghost', rollback: { onReview: mock() } },
    );
    expect(screen.queryByRole('heading', { name: 'Roll back' })).toBeNull();
    expect(screen.queryByRole('button', { name: 'Roll back…' })).toBeNull();
  });

  test('an absent workload inventory still allows the whole-registration explicit Git revision', async () => {
    const onReview = mock();
    const user = userEvent.setup();
    renderStatus(
      readOf(found({ selected: 'not_asked', why: { why: 'not_synced' } }, { workloads: [] })),
      { rollback: { onReview } },
    );
    await user.click(screen.getByRole('button', { name: 'Roll back…' }));
    const dialog = screen.getByRole('dialog', { name: 'Roll back web-prod' });
    // The absent inventory is said as absent — never as a measured zero.
    expect(
      within(dialog).getByText(
        'The read reported no workload inventory for this registration, so there is no workload to select: the ask can only address the whole registration.',
      ),
    ).toBeDefined();
    expect(within(dialog).queryByText(/0 workloads/)).toBeNull();
    await user.click(
      within(dialog).getByRole('radio', { name: 'A specific revision or image digest' }),
    );
    await user.type(within(dialog).getByLabelText('Revision or digest'), 'v1.2.3');
    await user.click(within(dialog).getByRole('button', { name: 'Review rollback' }));
    expect(onReview).toHaveBeenCalledTimes(1);
    expect(onReview).toHaveBeenCalledWith({
      registration: 'web-prod',
      scope: { scope: 'registration' },
      target: { to: 'explicit', value: 'v1.2.3' },
    });
  });

  test('the copy distinguishes the targetRevision change from the persistent pin', async () => {
    const user = userEvent.setup();
    renderStatus(readOf(withPick('web')), { workload: 'web', rollback: { onReview: mock() } });
    await user.click(screen.getByRole('button', { name: 'Roll back…' }));
    const dialog = screen.getByRole('dialog', { name: 'Roll back web-prod' });
    expect(
      within(dialog).getByText(
        'No revision is sent. The native review decides what “previous” is here: the retained image digest, where one is held, otherwise the previous entry of the Git history.',
      ),
    ).toBeDefined();
    expect(
      within(dialog).getByText(
        'A Git revision (commit, tag or branch) changes the registration’s targetRevision — every workload in the bundle moves. A canonical sha256 digest pins one workload’s image, and it stops following its tag until Unpin.',
      ),
    ).toBeDefined();
    expect(within(dialog).getByRole('button', { name: 'Review rollback' })).toBeDefined();
    expect(within(dialog).queryByRole('button', { name: 'Roll back' })).toBeNull();
  });
});

describe('AppStatusScreen — the Unpin entry point (WI-1122)', () => {
  /** The registration's own name differs from every workload it deploys: an unpin ask that
   *  derived a workload from the registration's name could only ever answer wrong, so the
   *  asks below must carry the read's own workload names. */
  const UNPIN_WORKLOADS: WorkloadRef[] = [
    { namespace: 'web', name: 'web' },
    { namespace: 'web', name: 'web-worker' },
  ];

  /** A found answer with the given pick actually carried and read, over the given bundle,
   *  with the given CR facts on the carried read (the pre-WI-1120 shape by default). */
  const withPick = (
    pick: string,
    cr: CrFacts = { cr: 'found', phase: 'Ready' },
    workloads: WorkloadRef[] = UNPIN_WORKLOADS,
  ): NamedRegistration =>
    found(
      {
        selected: 'read',
        detail: {
          workload: { namespace: 'web', name: pick },
          cr,
          pods: { kind: 'listed', pods: [] },
        },
      },
      { workloads },
    );

  test('without a real prepare callback wired there is no unpin control anywhere', () => {
    renderStatus(readOf(withPick('web-worker')));
    expect(screen.queryByRole('heading', { name: 'Unpin' })).toBeNull();
    expect(screen.queryByRole('button', { name: 'Review the pin…' })).toBeNull();
  });

  test('missing, unreachable, and no-report answers show no unpin even wired', () => {
    const wired: AppStatusScreenProps['unpin'] = { onPrepare: mock() };
    const answers: AppStatusScreenProps['read'][] = [
      readOf({ registration: 'missing' }),
      readOf(null, pack.reaches.unreachable),
      readOf(null),
    ];
    for (const read of answers) {
      const view = render(
        <AppStatusScreen
          target="prod-eu"
          registration="web-prod"
          workload="web-worker"
          lastContact={CONTACT}
          now={NOW}
          actions={actions()}
          read={read}
          fetching={false}
          polling={false}
          lastReadAt={pack.at}
          refreshOpen={false}
          onBack={mock()}
          onChooseWorkload={mock()}
          unpin={wired}
        />,
      );
      expect(view.queryByRole('heading', { name: 'Unpin' })).toBeNull();
      expect(view.queryByRole('button', { name: 'Review the pin…' })).toBeNull();
      view.unmount();
    }
  });

  test('the picked workload asks once, exactly itself, with the pin said from the read’s own facts', async () => {
    const onPrepare = mock();
    const user = userEvent.setup();
    renderStatus(
      readOf(
        withPick('web-worker', {
          cr: 'found',
          phase: 'Ready',
          pin: { pin: 'pinned', reference: 'ghcr.io/acme/web@sha256:abc' },
        }),
      ),
      { workload: 'web-worker', unpin: { onPrepare } },
    );
    expect(
      screen.getByText(
        'Workload web-worker is pinned to ghcr.io/acme/web@sha256:abc — its image-pin annotation, as this page read it.',
      ),
    ).toBeDefined();
    await user.click(screen.getByRole('button', { name: 'Review the pin…' }));
    expect(onPrepare).toHaveBeenCalledTimes(1);
    expect(onPrepare).toHaveBeenCalledWith({ registration: 'web-prod', workload: 'web-worker' });
    // Exactly the identity above: no namespace, no annotation, no old pin value, no manager.
    expect(onPrepare).not.toHaveBeenCalledWith(
      expect.objectContaining({
        namespace: expect.anything(),
        annotation: expect.anything(),
        manager: expect.anything(),
      }),
    );
    expect(onPrepare).not.toHaveBeenCalledWith({ registration: 'web-prod', workload: 'web' });
  });

  test('an unpicked sole placed workload is offered explicitly by name', async () => {
    const onPrepare = mock();
    const user = userEvent.setup();
    renderStatus(
      readOf(
        found(
          { selected: 'not_asked', why: { why: 'not_synced' } },
          { workloads: [{ namespace: 'web', name: 'web' }] },
        ),
      ),
      { unpin: { onPrepare } },
    );
    // No pin was measured on this page: the copy may not claim one exists.
    expect(screen.queryByText(/is pinned to/)).toBeNull();
    await user.click(screen.getByRole('button', { name: 'Review the pin…' }));
    expect(onPrepare).toHaveBeenCalledTimes(1);
    expect(onPrepare).toHaveBeenCalledWith({ registration: 'web-prod', workload: 'web' });
  });

  test('an unpicked bundle asks the reader to pick: no ask of its own, and reading prepares nothing', async () => {
    const onPrepare = mock();
    const onChooseWorkload = mock();
    const user = userEvent.setup();
    renderStatus(
      readOf(
        found({
          selected: 'not_asked',
          why: { why: 'choose_workload', available: ['web', 'web-worker'] },
        }),
      ),
      { onChooseWorkload, unpin: { onPrepare } },
    );
    expect(screen.getByText(/choose a workload above/)).toBeDefined();
    expect(screen.queryByRole('button', { name: 'Review the pin…' })).toBeNull();
    await user.click(screen.getByRole('button', { name: 'Read web-worker' }));
    expect(onChooseWorkload).toHaveBeenCalledWith('web-worker');
    expect(onPrepare).not.toHaveBeenCalled();
  });

  test('an unpicked sole workload with no resolvable namespace is not offered as the unambiguous one', () => {
    renderStatus(
      readOf(
        found(
          { selected: 'not_asked', why: { why: 'namespace_unknown', name: 'web' } },
          { workloads: [{ namespace: null, name: 'web' }] },
        ),
      ),
      { unpin: { onPrepare: mock() } },
    );
    expect(screen.queryByRole('button', { name: 'Review the pin…' })).toBeNull();
    expect(screen.getByText(/choose a workload above/)).toBeDefined();
  });

  test('a stale pick is never defaulted to a neighbour: an unknown pick shows no unpin control', () => {
    renderStatus(
      readOf(
        found({
          selected: 'not_asked',
          why: { why: 'unknown_workload', asked: 'ghost', available: ['web', 'web-worker'] },
        }),
      ),
      { workload: 'ghost', unpin: { onPrepare: mock() } },
    );
    expect(screen.queryByRole('heading', { name: 'Unpin' })).toBeNull();
    expect(screen.queryByRole('button', { name: 'Review the pin…' })).toBeNull();
  });

  test('a pick whose name the bundle reports twice is never asked by bare name', () => {
    renderStatus(
      readOf(
        found(
          { selected: 'not_asked', why: { why: 'not_synced' } },
          {
            workloads: [
              { namespace: 'red', name: 'web' },
              { namespace: 'blue', name: 'web' },
            ],
          },
        ),
      ),
      { workload: 'web', unpin: { onPrepare: mock() } },
    );
    expect(screen.queryByRole('heading', { name: 'Unpin' })).toBeNull();
    expect(screen.queryByRole('button', { name: 'Review the pin…' })).toBeNull();
  });

  test('a measured no-pin says so and offers no ask at all', () => {
    const onPrepare = mock();
    renderStatus(
      readOf(withPick('web', { cr: 'found', phase: 'Ready', pin: { pin: 'not_pinned' } })),
      {
        workload: 'web',
        unpin: { onPrepare },
      },
    );
    expect(
      screen.getByText(
        'The workload CR was read whole and carries no image-pin annotation: web is not pinned. There is nothing to release.',
      ),
    ).toBeDefined();
    expect(screen.queryByRole('button', { name: 'Review the pin…' })).toBeNull();
    expect(onPrepare).not.toHaveBeenCalled();
  });

  test.each([
    {
      name: 'a malformed annotation',
      cr: { cr: 'found', phase: 'Ready', pin: { pin: 'malformed' } } as CrFacts,
    },
    {
      name: 'a carried read without pin facts',
      cr: { cr: 'found', phase: 'Ready' } as CrFacts,
    },
    {
      name: 'a refused CR read',
      cr: { cr: 'failed', reason: 'forbidden' } as CrFacts,
    },
    {
      name: 'an inner CR that answered missing',
      cr: { cr: 'missing' } as CrFacts,
    },
  ])(
    '$name is unavailable, never absence: the check stays askable without implying a pin',
    async ({ cr }) => {
      const onPrepare = mock();
      const user = userEvent.setup();
      renderStatus(readOf(withPick('web-worker', cr)), {
        workload: 'web-worker',
        unpin: { onPrepare },
      });
      expect(screen.queryByText(/is pinned to/)).toBeNull();
      expect(screen.queryByText(/is not pinned/)).toBeNull();
      await user.click(screen.getByRole('button', { name: 'Review the pin…' }));
      expect(onPrepare).toHaveBeenCalledTimes(1);
      expect(onPrepare).toHaveBeenCalledWith({ registration: 'web-prod', workload: 'web-worker' });
    },
  );

  test('no reported workloads — no unpin section even with wiring', () => {
    renderStatus(
      readOf(found({ selected: 'not_asked', why: { why: 'not_synced' } }, { workloads: [] })),
      { unpin: { onPrepare: mock() } },
    );
    expect(screen.queryByRole('heading', { name: 'Unpin' })).toBeNull();
    expect(screen.queryByRole('button', { name: 'Review the pin…' })).toBeNull();
  });

  test('the copy says what releasing does: tag following resumes and this one workload may roll forward', () => {
    renderStatus(readOf(withPick('web')), { workload: 'web', unpin: { onPrepare: mock() } });
    expect(screen.getByText(/resumes tag following after reconciliation/)).toBeDefined();
    expect(screen.getByText(/may roll this one workload forward/)).toBeDefined();
    expect(screen.getByText(/read-only review/)).toBeDefined();
  });
});

describe('AppStatusScreen — the Open section’s no-Service explanations (WI-1167)', () => {
  /** The Open section's wiring with one finished, refused run: the panel's own end banner. */
  const openRefused = (why: NoOpenRead): AppOpenPanelWiring => ({
    state: {
      status: 'ended',
      ask: { workload: null, containerPort: null, localPort: null, openBrowser: false },
      opId: 7,
      end: { kind: 'finished', facts: { open: 'refused', why } },
    },
    lines: [],
    hasView: true,
    form: { containerPort: '', localPort: '' },
    onForm: () => {},
    askOpen: true,
    stopOpen: false,
    stopping: false,
    ready: null,
    readyUrl: null,
    onAsk: () => {},
    onStop: () => {},
    onContinue: null,
  });

  test('a registration with no AppRafter workload says its primary Service is unknown — never the no-match words', () => {
    renderStatus(readOf(found({ selected: 'not_asked', why: { why: 'not_synced' } })), {
      open: openRefused({ why: 'no_workloads' }),
    });
    expect(screen.getByRole('heading', { name: 'The primary Service is unknown' })).toBeDefined();
    expect(screen.getByText(/renders raw Kubernetes resources/)).toBeDefined();
    expect(screen.getByText(/none is guessed/)).toBeDefined();
    // The two no-Service answers stay distinguishable on the page.
    expect(screen.queryByRole('heading', { name: 'No Service to forward' })).toBeNull();
  });

  test('a known workload whose labels matched no Service names the three valid causes', () => {
    renderStatus(readOf(found({ selected: 'not_asked', why: { why: 'not_synced' } })), {
      open: openRefused({ why: 'no_service_match' }),
    });
    expect(screen.getByRole('heading', { name: 'No Service to forward' })).toBeDefined();
    expect(screen.getByText(/has not rendered/)).toBeDefined();
    expect(screen.getByText(/spec\.expose/)).toBeDefined();
    expect(screen.getByText(/overrides the labels/)).toBeDefined();
    expect(screen.queryByText('The primary Service is unknown')).toBeNull();
  });
});

describe('AppStatusScreen — the Logs section under a denied pod listing (WI-1166)', () => {
  /** One recorded ask: the follow flag, the explicit pod argument, and the form it went with. */
  interface RecordedAsk {
    readonly follow: boolean;
    readonly pod: string | undefined;
    readonly form: AppLogsForm;
  }

  /** The screen with a live Logs wiring: the form is component state exactly as the host's
   *  hook owns it, and every ask is recorded with the form it carried. The carried child
   *  read's pod listing is DENIED (partial RBAC): no pod rows, no per-pod asks. */
  function StatusWithLogs({ asks }: { asks: RecordedAsk[] }) {
    const [form, setForm] = useState<AppLogsForm>({ pod: null, tail: '', container: '' });
    const logs: AppLogsPanelWiring = {
      state: { status: 'idle' },
      lines: [],
      hasView: false,
      form,
      onForm: setForm,
      askOpen: true,
      stopOpen: false,
      onAsk: (follow, pod) => asks.push({ follow, pod, form }),
      onStop: () => {},
    };
    return (
      <AppStatusScreen
        target="prod-eu"
        registration="web-prod"
        workload="web"
        lastContact={CONTACT}
        now={NOW}
        actions={actions()}
        read={readOf(
          found({
            selected: 'read',
            detail: {
              workload: { namespace: 'web', name: 'web' },
              cr: { cr: 'found', phase: 'Ready' },
              pods: { kind: 'failed', reason: 'forbidden' },
            },
          }),
        )}
        fetching={false}
        polling={false}
        lastReadAt={pack.at}
        refreshOpen={false}
        onBack={mock()}
        onChooseWorkload={mock()}
        logs={logs}
      />
    );
  }

  test('a known pod name stays askable when the listing was denied, and the ask carries it', async () => {
    const asks: RecordedAsk[] = [];
    const user = userEvent.setup();
    render(<StatusWithLogs asks={asks} />);
    // The section is there (a found registration), the pod read's refusal is said in its
    // own place, and the pod choice offers no discovered names — only the typed one.
    expect(screen.getByRole('heading', { name: 'Logs' })).toBeDefined();
    expect(
      screen.getByText(
        'The pod read was refused — the account may not read it. The CR’s facts above stand.',
      ),
    ).toBeDefined();
    const select = screen.getByLabelText('Pod') as HTMLSelectElement;
    expect(select.value).toBe('');
    const options = within(select)
      .getAllByRole('option')
      .map((option) => option.textContent);
    expect(options).toEqual(['All pods in web']);
    // The typed name rides the ask exactly as given — a known pod stays readable.
    await user.type(screen.getByLabelText('Pod name'), 'web-7f9a1');
    await user.click(screen.getByRole('button', { name: 'Read logs' }));
    if (asks.length !== 1 || asks[0] === undefined) {
      throw new Error(`expected exactly one recorded ask, got ${asks.length}`);
    }
    const made = asks[0];
    expect(made.follow).toBe(false);
    expect(made.pod).toBeUndefined();
    expect(made.form.pod).toBe('web-7f9a1');
  });
});
