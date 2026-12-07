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
import { cleanup, render, screen, within } from '@testing-library/react';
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
 *  an override left out keeps the old answer's shape (the fact is absent, unavailable).
 *  `operationsEligible` defaults true — the demo facts' rows are managed `apps`
 *  registrations, the eligible default — and can be overridden for WI-1158's read-only
 *  rows. The WI-1157 diagnostics follow the same rule — left out, the answer predates them. */
function found(
  selected: RegistrationStatus['selected'],
  overrides: Partial<{
    row: AppListRow;
    application: string | null;
    workloads: WorkloadRef[];
    siblings: RegistrationStatus['siblings'];
    targetRevision: string;
    syncRevision: string;
    operationsEligible: boolean;
    project: string;
    sourcePath: string;
    argoHealth: string;
    conditions: RegistrationStatus['conditions'];
    history: RegistrationStatus['history'];
    resources: RegistrationStatus['resources'];
    /** The bundle overview (WI-1161); left out, the answer predates the fact. */
    bundle: RegistrationStatus['bundle'];
  }> = {},
): NamedRegistration {
  return {
    registration: 'found',
    status: {
      row: overrides.row ?? ROW,
      application: 'application' in overrides ? (overrides.application as string | null) : 'web',
      workloads: overrides.workloads ?? WORKLOADS,
      operationsEligible: overrides.operationsEligible ?? true,
      siblings: overrides.siblings ?? { siblings: 'listed', rows: [] },
      ...(overrides.targetRevision !== undefined && {
        targetRevision: overrides.targetRevision,
      }),
      ...(overrides.syncRevision !== undefined && { syncRevision: overrides.syncRevision }),
      ...(overrides.project !== undefined && { project: overrides.project }),
      ...(overrides.sourcePath !== undefined && { sourcePath: overrides.sourcePath }),
      ...(overrides.argoHealth !== undefined && { argoHealth: overrides.argoHealth }),
      ...(overrides.conditions !== undefined && { conditions: overrides.conditions }),
      ...(overrides.history !== undefined && { history: overrides.history }),
      ...(overrides.resources !== undefined && { resources: overrides.resources }),
      ...(overrides.bundle !== undefined && { bundle: overrides.bundle }),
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
      onOpenRegistration={mock()}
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
  test('the registration row, the label, and the sibling scope in its own words', async () => {
    const user = userEvent.setup();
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
    const facts = screen.getByLabelText('Registration facts of web-prod');
    expect(within(facts).getByText('production')).toBeDefined();
    expect(within(facts).getByText('web')).toBeDefined();
    expect(within(facts).getByText('Healthy')).toBeDefined();
    await user.click(screen.getByRole('tab', { name: /History & Siblings/ }));
    const meta = screen.getByLabelText('Argo CD metadata');
    expect(
      within(meta).getByText('none — a legacy registration (no application label)'),
    ).toBeDefined();
    expect(
      screen.getByText(
        'This registration carries no application label, so it has no sibling scope: nothing else was asked, and nothing is implied.',
      ),
    ).toBeDefined();
  });

  test('the sibling scope’s listed rows are their own table; an empty list is a fact', async () => {
    const user = userEvent.setup();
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
          operationsEligible: true,
          selected: { selected: 'not_asked', why: { why: 'not_synced' } },
        },
      }),
    );
    await user.click(screen.getByRole('tab', { name: /History & Siblings/ }));
    const siblings = screen.getByRole('table', { name: 'Sibling registrations' });
    expect(within(siblings).getByText('web-staging')).toBeDefined();
    expect(within(siblings).getByText('staging')).toBeDefined();
  });

  test('a refused sibling scope is said beside the primary’s facts, never folded into them', async () => {
    const user = userEvent.setup();
    renderStatus(
      readOf({
        registration: 'found',
        status: {
          row: ROW,
          application: 'web',
          workloads: WORKLOADS,
          siblings: { siblings: 'unavailable', reason: 'forbidden' },
          operationsEligible: true,
          selected: { selected: 'not_asked', why: { why: 'not_synced' } },
        },
      }),
    );
    expect(screen.getByLabelText('Registration facts of web-prod')).toBeDefined();
    await user.click(screen.getByRole('tab', { name: /History & Siblings/ }));
    expect(
      screen.getByText(
        'The other registrations of this application could not be read — the account may not read it. The facts above stay as they were read.',
      ),
    ).toBeDefined();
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
    const workerBtn = screen.getByRole('button', { name: 'Read web-worker' });
    expect(workerBtn.getAttribute('title')).toBe('namespace unknown');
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
    expect(screen.getByRole('heading', { name: 'Workload web' })).toBeDefined();
    expect(
      screen.getByText('the bundle’s only reported workload, read without an explicit pick'),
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
        onOpenRegistration={mock()}
      />,
    );
    expect(unsynced.getByRole('heading', { name: 'No workload to read yet' })).toBeDefined();
    // Zero reported refs are worded as a report, never as a sync verdict.
    expect(
      unsynced.getByText(/No AppRafter workloads were reported for this registration/),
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
        onOpenRegistration={mock()}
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
        onOpenRegistration={mock()}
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
        onOpenRegistration={mock()}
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
    const facts = screen.getByLabelText('Registration facts of web-prod');
    expect(within(facts).getByText('main')).toBeDefined();
    expect(within(facts).getByText('abc123')).toBeDefined();
    expect(
      screen.getByText(/Requested Git revision vs synced revision — kept separate/),
    ).toBeDefined();
  });

  test('an old answer without the revision facts shows the unmeasured dash, never a verdict', () => {
    renderStatus(readOf(found({ selected: 'not_requested' })));
    const facts = screen.getByLabelText('Registration facts of web-prod');
    const items = [...facts.querySelectorAll('.kv-item')].map((el) => el.textContent);
    expect(items.some((t) => t === 'Requested Git revision—')).toBe(true);
    expect(items.some((t) => t === 'Synced revision—')).toBe(true);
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
        onOpenRegistration={mock()}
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
        onOpenRegistration={mock()}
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
          onOpenRegistration={mock()}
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
          onOpenRegistration={mock()}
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
        onOpenRegistration={mock()}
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
          onOpenRegistration={mock()}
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
    expect(screen.getByText('Pinned to ghcr.io/acme/web@sha256:abc')).toBeDefined();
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
    expect(screen.queryByText(/Pinned to/)).toBeNull();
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
        'The workload CR was read whole and carries no image-pin annotation: it is not pinned.',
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
    renderStatus(
      readOf(
        withPick('web', {
          cr: 'found',
          phase: 'Ready',
          pin: { pin: 'pinned', reference: 'ghcr.io/acme/web@sha256:abc' },
        }),
      ),
      { workload: 'web', unpin: { onPrepare: mock() } },
    );
    expect(screen.getByText(/resumes tag following/)).toBeDefined();
    expect(screen.getByText(/may roll this one workload forward/)).toBeDefined();
    expect(screen.getByRole('button', { name: 'Review the pin…' })).toBeDefined();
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

  test('a registration with no AppRafter workload says its primary Service is unknown — never the no-match words', async () => {
    const user = userEvent.setup();
    renderStatus(readOf(found({ selected: 'not_asked', why: { why: 'not_synced' } })), {
      open: openRefused({ why: 'no_workloads' }),
    });
    await user.click(screen.getByRole('button', { name: 'Open…' }));
    expect(screen.getByRole('heading', { name: 'The primary Service is unknown' })).toBeDefined();
    expect(screen.getByText(/renders raw Kubernetes resources/)).toBeDefined();
    expect(screen.getByText(/none is guessed/)).toBeDefined();
    // The two no-Service answers stay distinguishable on the page.
    expect(screen.queryByRole('heading', { name: 'No Service to forward' })).toBeNull();
  });

  test('a known workload whose labels matched no Service names the three valid causes', async () => {
    const user = userEvent.setup();
    renderStatus(readOf(found({ selected: 'not_asked', why: { why: 'not_synced' } })), {
      open: openRefused({ why: 'no_service_match' }),
    });
    await user.click(screen.getByRole('button', { name: 'Open…' }));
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
        onOpenRegistration={mock()}
        logs={logs}
      />
    );
  }

  test('a known pod name stays askable when the listing was denied, and the ask carries it', async () => {
    const asks: RecordedAsk[] = [];
    const user = userEvent.setup();
    render(<StatusWithLogs asks={asks} />);
    // The pod read's refusal is shown in Overview & Pods, then the Logs tab opens the typed choice.
    expect(
      screen.getByText(
        'The pod read was refused — the account may not read it. The CR’s facts above stand.',
      ),
    ).toBeDefined();
    await user.click(screen.getByRole('tab', { name: 'Logs' }));
    expect(screen.getByRole('region', { name: 'Workload logs' })).toBeDefined();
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

describe('AppStatusScreen — the explicit read-only state (WI-1158)', () => {
  test('a row outside the default visibility says read-only and advertises no write or stream section', () => {
    // The answer's own eligibility fact: an unmanaged or wrong-AppProject row the
    // wider list scope surfaced. The host passes no wirings and the screen says why.
    renderStatus(
      readOf(
        found({ selected: 'not_asked', why: { why: 'not_synced' } }, { operationsEligible: false }),
      ),
      { readOnly: true },
    );
    expect(screen.getByText(/Read-only:/)).toBeDefined();
    expect(screen.queryByRole('button', { name: 'Open…' })).toBeNull();
    expect(screen.queryByRole('button', { name: 'Remove…' })).toBeNull();
    // The read itself is unaffected: the registration's own facts grid stands.
    expect(screen.getByLabelText('Registration facts of web-prod')).toBeDefined();
  });

  test('an eligible registration shows no read-only note — the default page is unchanged', () => {
    renderStatus(readOf(found({ selected: 'not_asked', why: { why: 'not_synced' } })));
    expect(screen.queryByText(/Read-only:/)).toBeNull();
    expect(screen.getByRole('group', { name: 'Workloads of this registration' })).toBeDefined();
  });

  test('one nondefault-project registration reads whole and read-only: its own ComparisonError, source facts and history stand beside no write sections', async () => {
    const user = userEvent.setup();
    const facts = renderStatus(
      readOf(
        found(
          { selected: 'not_asked', why: { why: 'not_synced' } },
          {
            operationsEligible: false,
            project: 'shop',
            sourcePath: 'charts/shop',
            argoHealth: 'Progressing',
            conditions: {
              items: [
                {
                  type: 'ComparisonError',
                  truncated: false,
                  lines: [
                    '::cue-cmp:: bundle_refuse: 2 workloads disagree on spec.environment',
                    '  web   declares: production',
                    '  cms   declares: staging',
                    '',
                    'Remedy: give every workload the same spec.environment, then re-sync.',
                  ],
                },
              ],
              dropped: 0,
            },
            history: [
              { id: 7, revision: 'rev-7', deployedAt: '2026-12-01T10:00:00Z' },
              { id: 6, revision: 'rev-6', deployedAt: '2026-11-30T10:00:00Z' },
              { id: 5, revision: 'rev-5', deployedAt: '2026-11-29T10:00:00Z' },
            ],
          },
        ),
      ),
      { readOnly: true },
    );

    // Read-only: the note says why, and no write or stream section is advertised.
    expect(facts.getByText(/Read-only:/)).toBeDefined();
    expect(screen.queryByRole('button', { name: 'Open…' })).toBeNull();

    // The registration's own facts stand in the same page: project, health.
    const factsGrid = screen.getByLabelText('Registration facts of web-prod');
    expect(within(factsGrid).getByText('shop')).toBeDefined();
    expect(within(factsGrid).getByText('Progressing')).toBeDefined();

    // The multiline ComparisonError keeps its line structure beside the read-only note.
    expect(screen.getByRole('heading', { name: 'Argo CD conditions' })).toBeDefined();
    expect(
      screen.getByText(
        'ComparisonError: ::cue-cmp:: bundle_refuse: 2 workloads disagree on spec.environment',
      ),
    ).toBeDefined();
    const block = screen.getByText(/Remedy: give every workload/);
    expect(block.textContent).toBe(
      '  web   declares: production\n  cms   declares: staging\n\nRemedy: give every workload the same spec.environment, then re-sync.',
    );

    // Source path and history ride in History & Siblings — newest first, at most three.
    await user.click(screen.getByRole('tab', { name: /History & Siblings/ }));
    expect(screen.getByText('charts/shop')).toBeDefined();
    expect(screen.getByText('#7')).toBeDefined();
    expect(screen.getByText('rev-7')).toBeDefined();
    expect(screen.getByText('2026-12-01T10:00:00Z')).toBeDefined();
    expect(screen.queryByText('#4')).toBeNull();
  });
});

describe('AppStatusScreen — the registration’s own Argo CD diagnostics (WI-1157)', () => {
  test('a ComparisonError keeps its line structure: the failing table and the remedy are lines', () => {
    renderStatus(
      readOf(
        found(
          { selected: 'not_asked', why: { why: 'not_synced' } },
          {
            conditions: {
              items: [
                {
                  type: 'ComparisonError',
                  truncated: false,
                  lines: [
                    '::cue-cmp:: bundle_refuse: 2 workloads disagree on spec.environment',
                    '  web   declares: production',
                    '  cms   declares: staging',
                    '',
                    'Remedy: give every workload the same spec.environment, then re-sync.',
                  ],
                },
              ],
              dropped: 0,
            },
          },
        ),
      ),
    );
    const heading = screen.getByRole('heading', { name: 'Argo CD conditions' });
    expect(heading).toBeDefined();
    // The first folded line rides the `<Type>:` line; the block below keeps the table
    // and the remedy as LINES — the raw text carries the newlines, not a folded sentence.
    expect(
      screen.getByText(
        'ComparisonError: ::cue-cmp:: bundle_refuse: 2 workloads disagree on spec.environment',
      ),
    ).toBeDefined();
    const block = screen.getByText(/Remedy: give every workload/);
    expect(block.textContent).toBe(
      '  web   declares: production\n  cms   declares: staging\n\nRemedy: give every workload the same spec.environment, then re-sync.',
    );
    expect(screen.queryByText(/bounded before it crossed/)).toBeNull();
    expect(screen.queryByText(/dropped by the wire bound/)).toBeNull();
  });

  test('credentials in a quoted failure read redacted; the remedy in the same block is intact', () => {
    // The redaction ran before the wire: what the screen receives already carries the
    // markers, so nothing secret is ever in the DOM — and the lines around the
    // redactions keep their structure and their actionable words.
    renderStatus(
      readOf(
        found(
          { selected: 'not_asked', why: { why: 'not_synced' } },
          {
            conditions: {
              items: [
                {
                  type: 'ComparisonError',
                  truncated: false,
                  lines: [
                    '::cue-cmp:: bundle_refuse: clone of https://[redacted]@git.example/acme/web?[redacted] failed',
                    'probe sent Authorization: [redacted]',
                    'operator key: [redacted]',
                    '  web   declares: production',
                    'Remedy: align spec.environment, then re-sync.',
                  ],
                },
              ],
              dropped: 0,
            },
          },
        ),
      ),
    );
    expect(screen.getByText(/clone of https:\/\/\[redacted\]@git\.example/)).toBeDefined();
    // The remaining lines render as one block; its RAW text carries the redactions
    // line by line — and nothing secret-shaped anywhere in the rendered body.
    const block = screen.getByText(/Remedy: align/);
    expect(block.textContent).toBe(
      'probe sent Authorization: [redacted]\noperator key: [redacted]\n  web   declares: production\nRemedy: align spec.environment, then re-sync.',
    );
    expect(document.body.textContent).not.toContain('sekret');
    expect(document.body.textContent).not.toContain('Bearer eyJ');
    expect(document.body.textContent).not.toContain('BEGIN');
  });

  test('a bound that cut the text before the wire is said in its own place', () => {
    renderStatus(
      readOf(
        found(
          { selected: 'not_asked', why: { why: 'not_synced' } },
          {
            conditions: {
              items: [
                {
                  type: 'ComparisonError',
                  truncated: true,
                  lines: ['::cue-cmp:: bundle_refuse: …'],
                },
              ],
              dropped: 0,
            },
          },
        ),
      ),
    );
    expect(screen.getByText(/bounded before it crossed to the screen/)).toBeDefined();
    expect(screen.getByText(/`app status` prints it whole/)).toBeDefined();
  });

  test('whole conditions dropped by the set bound are counted, never silently shortened', () => {
    renderStatus(
      readOf(
        found(
          { selected: 'not_asked', why: { why: 'not_synced' } },
          {
            conditions: {
              items: [{ type: 'ComparisonError', truncated: false, lines: ['refused'] }],
              dropped: 2,
            },
          },
        ),
      ),
    );
    expect(screen.getByText('ComparisonError: refused')).toBeDefined();
    expect(
      screen.getByText(
        '2 further conditions were dropped by the wire bound and are not shown here; `app status` prints the whole set.',
      ),
    ).toBeDefined();
  });

  test('the registration’s own health and the child roll-up are two distinct rows', () => {
    renderStatus(
      readOf(
        found(
          { selected: 'not_asked', why: { why: 'not_synced' } },
          {
            argoHealth: 'Progressing',
            row: {
              ...ROW,
              health: {
                source: 'bundle',
                fold: { worst: 'Degraded', worstCount: 1, total: 2, pinned: 0 },
              },
            },
          },
        ),
      ),
    );
    const facts = screen.getByLabelText('Registration facts of web-prod');
    expect(within(facts).getByText('Argo CD health')).toBeDefined();
    expect(within(facts).getByText('Workload health')).toBeDefined();
    expect(within(facts).getByText('Progressing')).toBeDefined();
    expect(within(facts).getByText('Degraded 1/2')).toBeDefined();
  });

  test('project and source directory are visible facts of the same read', async () => {
    const user = userEvent.setup();
    renderStatus(
      readOf(
        found(
          { selected: 'not_asked', why: { why: 'not_synced' } },
          {
            project: 'apps',
            sourcePath: 'deploy/prod',
          },
        ),
      ),
    );
    const facts = screen.getByLabelText('Registration facts of web-prod');
    expect(within(facts).getByText('Project')).toBeDefined();
    expect(within(facts).getByText('apps')).toBeDefined();
    await user.click(screen.getByRole('tab', { name: /History & Siblings/ }));
    const meta = screen.getByLabelText('Argo CD metadata');
    expect(within(meta).getByText('Source path')).toBeDefined();
    expect(within(meta).getByText('deploy/prod')).toBeDefined();
  });

  test('the history table renders the carried deployments newest-first, dropping nothing', async () => {
    const user = userEvent.setup();
    // The typed answer carries AT MOST three (the projection caps — pinned in core, where
    // five dated deployments fold to the newest three). The screen re-derives nothing: it
    // renders the carried rows in the carried order, so five here would have to stay five.
    const entry = (id: number) => ({
      id,
      revision: `rev-${id}`,
      deployedAt: `2026-01-0${id}T10:00:00Z`,
    });
    renderStatus(
      readOf(
        found(
          { selected: 'not_asked', why: { why: 'not_synced' } },
          {
            history: [entry(5), entry(4), entry(3)],
          },
        ),
      ),
    );
    await user.click(screen.getByRole('tab', { name: /History & Siblings/ }));
    const revisions = screen.getByRole('table', { name: 'Recent revisions' });
    expect(within(revisions).getByText('#5')).toBeDefined();
    expect(within(revisions).getByText('rev-5')).toBeDefined();
    expect(within(revisions).getByText('2026-01-05T10:00:00Z')).toBeDefined();
    expect(within(revisions).getByText('#3')).toBeDefined();
    expect(screen.getByText(/Newest first, at most three/)).toBeDefined();
    // The carried order is the render order: the newest deployment is the first body row.
    const cells = Array.from(revisions.querySelectorAll('tbody td')).map((td) => td.textContent);
    expect(cells.indexOf('#5')).toBeLessThan(cells.indexOf('#3'));
  });

  test('a raw tracked Service renders beside the workload, its unhealth-checked verdict unmeasured', async () => {
    const user = userEvent.setup();
    renderStatus(
      readOf(
        found(
          { selected: 'not_asked', why: { why: 'not_synced' } },
          {
            resources: [
              {
                kind: 'Application',
                name: 'web',
                namespace: 'team',
                status: 'Synced',
                health: 'Healthy',
              },
              { kind: 'Service', name: 'web-svc', namespace: 'team', status: 'Synced' },
            ],
          },
        ),
      ),
    );
    await user.click(screen.getByRole('tab', { name: 'Resources' }));
    const resources = screen.getByRole('table', { name: 'Tracked resources' });
    expect(within(resources).getByText('Service')).toBeDefined();
    expect(within(resources).getByText('web-svc')).toBeDefined();
    expect(within(resources).getByText('Application')).toBeDefined();
    expect(within(resources).getByText('Healthy')).toBeDefined();
    // The Service Argo CD has not health-checked shows the unmeasured marker, never an
    // invented verdict. The row's own cells carry no '—' twice, so the marker count is exact.
    expect(within(resources).getAllByText('—').length).toBe(1);
  });

  test('an old answer without the diagnostics stays honest: absence is said, never measured-empty', async () => {
    const user = userEvent.setup();
    // No WI-1157 fields at all — the shape an answer recorded before this slice has.
    renderStatus(readOf(found({ selected: 'not_asked', why: { why: 'not_synced' } })));
    const facts = screen.getByLabelText('Registration facts of web-prod');
    // Project and the two revisions are all unmeasured on this old shape —
    // the marker, never a made-up default or a zero.
    expect(within(facts).getAllByText('—').length).toBeGreaterThanOrEqual(2);
    expect(
      screen.getByText(
        'This read carried no Argo CD conditions facts, so nothing is claimed here.',
      ),
    ).toBeDefined();
    await user.click(screen.getByRole('tab', { name: 'Resources' }));
    expect(
      screen.getByText(
        'This read carried no tracked-resource facts — Argo CD has not reported `status.resources[]` here.',
      ),
    ).toBeDefined();
    await user.click(screen.getByRole('tab', { name: /History & Siblings/ }));
    expect(
      screen.getByText('This read carried no sync-history facts, so nothing is claimed here.'),
    ).toBeDefined();
  });

  test('measured-empty is its own honest fact, distinct from absence', async () => {
    const user = userEvent.setup();
    renderStatus(
      readOf(
        found(
          { selected: 'not_asked', why: { why: 'not_synced' } },
          {
            conditions: { items: [], dropped: 0 },
            history: [],
            resources: [],
          },
        ),
      ),
    );
    expect(screen.getByText('Argo CD reported no conditions for this registration.')).toBeDefined();
    // And absence's "carried no facts" wording is not on the screen beside it.
    expect(screen.queryByText(/carried no Argo CD conditions facts/)).toBeNull();
    await user.click(screen.getByRole('tab', { name: 'Resources' }));
    expect(
      screen.getByText('Argo CD reported no tracked resources for this registration.'),
    ).toBeDefined();
    await user.click(screen.getByRole('tab', { name: /History & Siblings/ }));
    expect(
      screen.getByText('Argo CD reported no deployments in this registration’s sync history.'),
    ).toBeDefined();
  });

  test('a registration-arm fallback keeps the old answer’s verdict visible as the Argo CD row', () => {
    // Health::Registration means the fold FELL BACK to `status.health.status`: for an
    // answer predating `argoHealth`, that one field is the registration's own verdict by
    // construction — carried forward, never dropped, and the roll-up row says there is none.
    renderStatus(
      readOf(
        found(
          { selected: 'not_asked', why: { why: 'not_synced' } },
          {
            row: { ...ROW, health: { source: 'registration', status: 'Healthy' } },
          },
        ),
      ),
    );
    const facts = screen.getByLabelText('Registration facts of web-prod');
    expect(within(facts).getByText('Healthy')).toBeDefined();
    expect(within(facts).getByText('none — no tracked workload roll-up')).toBeDefined();
  });
});

describe('AppStatusScreen — the bundle overview (WI-1161)', () => {
  /** The demo overview: a whole-bundle ask that both bulk reads answered. */
  const READ_BUNDLE: RegistrationStatus['bundle'] = {
    bundle: 'read',
    namespace: 'web',
    crs: { read: 'listed' },
    pods: { read: 'listed' },
    rows: [
      {
        name: 'web',
        phase: 'Ready',
        image: 'ghcr.io/acme/web:1.9',
        pods: { ready: 2, total: 2 },
      },
      {
        // A CR writing no phase and reporting no image; a pod bucket that matched
        // nothing: measured absences and a MEASURED zero — never invented words.
        name: 'web-worker',
        pods: { ready: 0, total: 0 },
      },
    ],
  };

  test('the read overview: phase, effective image, ready/total — 0/0 stays a zero', () => {
    renderStatus(
      readOf(found({ selected: 'not_asked', why: { why: 'not_synced' } }, { bundle: READ_BUNDLE })),
    );
    const table = screen.getByRole('table', { name: 'Workload overview (namespace web)' });
    expect(within(table).getByText('Ready')).toBeDefined();
    expect(within(table).getByText('ghcr.io/acme/web:1.9')).toBeDefined();
    expect(within(table).getByText('2/2')).toBeDefined();
    // The measured zero is the zero it is — never the unmeasured marker.
    expect(within(table).getByText('0/0')).toBeDefined();
    // The measured-absent cells of the second workload.
    const dashes = within(table).getAllByText('—');
    expect(dashes.length).toBe(2);
  });

  test('an overview row is the exact drill-in ask', async () => {
    const onChooseWorkload = mock();
    const user = userEvent.setup();
    renderStatus(
      readOf(found({ selected: 'not_asked', why: { why: 'not_synced' } }, { bundle: READ_BUNDLE })),
      { onChooseWorkload },
    );
    await user.click(
      within(screen.getByRole('table', { name: 'Workload overview (namespace web)' })).getByRole(
        'button',
        { name: 'web-worker' },
      ),
    );
    expect(onChooseWorkload).toHaveBeenCalledWith('web-worker');
  });

  test('a refused CR list leaves phase and image unmeasured beside the pod counts', () => {
    renderStatus(
      readOf(
        found(
          { selected: 'not_asked', why: { why: 'not_synced' } },
          {
            bundle: {
              bundle: 'read',
              namespace: 'web',
              crs: { read: 'denied', reason: 'forbidden' },
              pods: { read: 'listed' },
              rows: [{ name: 'web', pods: { ready: 1, total: 2 } }],
            },
          },
        ),
      ),
    );
    const table = screen.getByRole('table', { name: 'Workload overview (namespace web)' });
    expect(within(table).getByText('1/2')).toBeDefined();
    const dashes = within(table).getAllByText('—');
    expect(dashes.length).toBe(2);
    expect(
      screen.getByText(/The workload-CR list was refused — the account may not read it/),
    ).toBeDefined();
  });

  test('a refused pod list leaves PODS unmeasured — never 0/0 — beside the CR facts', () => {
    renderStatus(
      readOf(
        found(
          { selected: 'not_asked', why: { why: 'not_synced' } },
          {
            bundle: {
              bundle: 'read',
              namespace: 'web',
              crs: { read: 'listed' },
              pods: { read: 'denied', reason: 'forbidden' },
              rows: [{ name: 'web', phase: 'Ready', image: 'ghcr.io/acme/web:1.9' }],
            },
          },
        ),
      ),
    );
    const table = screen.getByRole('table', { name: 'Workload overview (namespace web)' });
    expect(within(table).getByText('Ready')).toBeDefined();
    expect(within(table).getByText('ghcr.io/acme/web:1.9')).toBeDefined();
    expect(within(table).getByText('—')).toBeDefined();
    expect(within(table).queryByText('0/0')).toBeNull();
    expect(
      screen.getByText(/The pod list was refused — the account may not read it/),
    ).toBeDefined();
    expect(screen.getByText(/PODS is unmeasured, never 0\/0/)).toBeDefined();
  });

  test('the shapes that are not a table say so, each in its own words', () => {
    renderStatus(
      readOf(
        found(
          { selected: 'not_asked', why: { why: 'not_synced' } },
          { bundle: { bundle: 'not_requested' } },
        ),
      ),
    );
    expect(
      screen.getByText(
        /No bundle overview was read: this registration was read for ONE exact workload/,
      ),
    ).toBeDefined();
    expect(screen.queryByRole('table', { name: /Workload overview/ })).toBeNull();

    cleanup();
    renderStatus(
      readOf(
        found(
          { selected: 'not_asked', why: { why: 'not_synced' } },
          { bundle: { bundle: 'no_workloads' } },
        ),
      ),
    );
    expect(
      screen.getByText(
        /No AppRafter workloads were reported for this registration, so there is no workload overview/,
      ),
    ).toBeDefined();

    cleanup();
    renderStatus(
      readOf(
        found(
          { selected: 'not_asked', why: { why: 'not_synced' } },
          { bundle: { bundle: 'mixed_namespaces' } },
        ),
      ),
    );
    expect(
      screen.getByText(
        /The workloads do not share one known namespace, so no namespace-scoped overview was read/,
      ),
    ).toBeDefined();
    expect(screen.getByText(/none was guessed, and no all-namespaces search ran/)).toBeDefined();

    // No bundle facts at all: an answer predating the overview says so — never an
    // empty table and never a claim.
    cleanup();
    renderStatus(readOf(found({ selected: 'not_asked', why: { why: 'not_synced' } })));
    expect(screen.getByText(/This read carried no bundle-overview facts/)).toBeDefined();
    expect(screen.queryByRole('table', { name: /Workload overview/ })).toBeNull();
  });
});

describe('AppStatusScreen — the sibling table (WI-1161)', () => {
  /** Two siblings: one whose OWN Argo verdict disagrees with its child roll-up, and one
   *  old-shape row with no own-health fact at all. */
  const SIBLINGS: RegistrationStatus['siblings'] = {
    siblings: 'listed',
    rows: [
      {
        name: 'api-staging',
        env: 'staging',
        destinationNamespace: 'api-staging',
        workloads: 1,
        repo: 'git.example/acme/api',
        sync: 'OutOfSync',
        health: {
          source: 'bundle',
          fold: { worst: 'Progressing', worstCount: 1, total: 1, pinned: 0 },
        },
        argoHealth: 'Healthy',
      },
      {
        name: 'api-legacy',
        env: null,
        destinationNamespace: null,
        workloads: null,
        repo: null,
        sync: null,
        health: { source: 'registration', status: 'Degraded' },
      },
    ],
  };

  test('HEALTH is the sibling’s OWN Argo verdict — the disagreeing roll-up is not shown as it', async () => {
    const user = userEvent.setup();
    renderStatus(
      readOf(
        found(
          { selected: 'not_asked', why: { why: 'not_synced' } },
          {
            row: { ...ROW, name: 'api-prod', application: undefined } as AppListRow,
            siblings: SIBLINGS,
          },
        ),
      ),
    );
    await user.click(screen.getByRole('tab', { name: /History & Siblings/ }));
    const table = screen.getByRole('table', { name: 'Sibling registrations' });
    const stagingRow = within(table).getByRole('button', { name: 'api-staging' }).closest('tr');
    expect(stagingRow).not.toBeNull();
    // The OWN verdict renders — and the child roll-up word appears NOWHERE in that row.
    expect(stagingRow && within(stagingRow as HTMLElement).getByText('Healthy')).toBeDefined();
    expect(stagingRow && within(stagingRow as HTMLElement).queryByText('Progressing')).toBeNull();
    // The whole-table sanity: the roll-up word is not a Health cell anywhere in it.
    expect(within(table).queryByText('Progressing')).toBeNull();
    // The environment, destination namespace and sync verdicts are the row's own facts.
    expect(within(table).getByText('OutOfSync')).toBeDefined();
    // The old-shape row: no own-health fact is the unmeasured marker, never the
    // registration-arm verdict standing in; an absent sync is the CLI's own word.
    const legacyRow = within(table).getByRole('button', { name: 'api-legacy' }).closest('tr');
    expect(legacyRow && within(legacyRow as HTMLElement).getByText('Unknown')).toBeDefined();
    // Namespace and Health are both absent facts here: the unmeasured marker, twice.
    expect(legacyRow && within(legacyRow as HTMLElement).getAllByText('—').length).toBe(2);
  });

  test('a sibling row’s click opens that exact registration', async () => {
    const onOpenRegistration = mock();
    const user = userEvent.setup();
    renderStatus(
      readOf(found({ selected: 'not_asked', why: { why: 'not_synced' } }, { siblings: SIBLINGS })),
      { onOpenRegistration },
    );
    await user.click(screen.getByRole('tab', { name: /History & Siblings/ }));
    await user.click(
      within(screen.getByRole('table', { name: 'Sibling registrations' })).getByRole('button', {
        name: 'api-staging',
      }),
    );
    expect(onOpenRegistration).toHaveBeenCalledWith('api-staging');
  });
});

describe('AppStatusScreen — polish: icon buttons, wrapping CR facts, and cell tooltips', () => {
  test('Pods Logs button is icon-only with accessible name and tooltip, and CR facts use wrapping container', () => {
    const onAsk = mock();
    renderStatus(
      readOf(
        found({
          selected: 'read',
          detail: {
            workload: { namespace: 'web', name: 'web' },
            cr: {
              cr: 'found',
              phase: 'Ready',
              image: {
                tag: 'ghcr.io/acme/web:v1',
                resolved:
                  'ghcr.io/acme/web@sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef',
                resolvedAt: '2026-12-01T11:55:00Z',
              },
            },
            pods: {
              kind: 'listed',
              pods: [
                {
                  name: 'web-very-long-pod-name-01',
                  ready: 1,
                  containers: 1,
                  phase: 'Running',
                  restarts: 0,
                  waiting: null,
                },
              ],
            },
          },
        }),
      ),
      {
        logs: {
          state: { status: 'idle' },
          lines: [],
          hasView: false,
          form: { pod: null, tail: '', container: '' },
          onForm: mock(),
          askOpen: true,
          stopOpen: false,
          onAsk,
          onStop: mock(),
        },
      },
    );

    const podsTable = screen.getByRole('table', { name: 'Pods' });
    const logsBtn = within(podsTable).getByRole('button', {
      name: 'Logs web-very-long-pod-name-01',
    });
    expect(logsBtn.getAttribute('title')).toBe('Logs web-very-long-pod-name-01');
    expect(logsBtn.textContent).toBe('');

    const firstCell = within(podsTable).getAllByRole('cell')[0];
    expect(firstCell?.getAttribute('title')).toBe('web-very-long-pod-name-01');

    const crLine = screen.getByText(/sha256:0123456789abcdef/);
    expect(crLine.closest('.app-cr-facts')).not.toBeNull();
  });

  test('Recent revisions rollback action is icon-only with tooltip and opens Rollback modal', async () => {
    const user = userEvent.setup();
    renderStatus(
      readOf(
        found(
          { selected: 'not_asked', why: { why: 'not_synced' } },
          {
            history: [{ id: 7, revision: '0123456789abcdef', deployedAt: '2026-12-01T10:00:00Z' }],
          },
        ),
      ),
      {
        rollback: {
          onReview: mock(),
        },
      },
    );

    await user.click(screen.getByRole('tab', { name: /History & Siblings/ }));
    const revTable = screen.getByRole('table', { name: 'Recent revisions' });
    const btn = within(revTable).getByRole('button', {
      name: 'Roll back to 0123456789abcdef',
    });
    expect(btn.getAttribute('title')).toBe('Roll back to 0123456789abcdef');
    expect(btn.textContent).toBe('');
    await user.click(btn);
    expect(screen.getByRole('dialog')).toBeDefined();
  });
});
