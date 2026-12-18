// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The workload diagnostics on the ordinary status screen (WI-1159), over diagnostic
// VALUES: the hold's reason and its operator explanation, the live problem line with
// its now/ago words and sighting count, the VPA sizing recommendation with the uncapped
// hint, the public URL as plain text (never a link), the effective probe segments with
// their budgets and (default)/(derived) labels, the image resolution time, and the pods'
// own ages and three-way env-config freshness (old, current, unknown — each its own
// word, and the rotation note riding only when a pod IS old). Old recorded answers stay
// honest: a read with no `diagnostics` field is unavailable, never healthy; a pod with
// no start stamp reads `?` and `unknown`. The clock is the screen's `now` prop — no
// ambient time anywhere.
import { describe, expect, mock, test } from 'bun:test';
import { render, screen, within } from '@testing-library/react';
import type { AppListRow } from '../../../ipc/generated/AppListRow';
import type { ClusterReach } from '../../../ipc/generated/ClusterReach';
import type { CrDiagnostics } from '../../../ipc/generated/CrDiagnostics';
import type { CrFacts } from '../../../ipc/generated/CrFacts';
import { H1_ACCESS_FIXTURES } from '../../../ipc/generated/fixtures/h1-access';
import type { LiveRead } from '../../../ipc/generated/LiveRead';
import type { NamedRegistration } from '../../../ipc/generated/NamedRegistration';
import type { PodFact } from '../../../ipc/generated/PodFact';
import type { RegistrationStatus } from '../../../ipc/generated/RegistrationStatus';
import type { WorkloadRef } from '../../../ipc/generated/WorkloadRef';
import type { AccessActions } from '../../access/AccessState';
import { AppStatusScreen, type AppStatusScreenProps } from '../AppStatusScreen';
import { formatPodAge, humanizeSeconds, probeWords } from './WorkloadDiagnostics';

const pack = H1_ACCESS_FIXTURES;
/** The fixed now the ages are pinned against: 2000-01-01T00:10:00Z in ms. */
const NOW = Date.parse('2000-01-01T00:10:00Z');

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
  workloads: 1,
  repo: 'git.example/acme/web',
  sync: 'Synced',
  health: { source: 'bundle', fold: { worst: 'Healthy', worstCount: 1, total: 1, pinned: 0 } },
};

const WEB: WorkloadRef = { namespace: 'web', name: 'web' };
const WORKLOADS: WorkloadRef[] = [WEB];

function found(selected: RegistrationStatus['selected']): NamedRegistration {
  return {
    registration: 'found',
    status: {
      row: ROW,
      application: 'web',
      workloads: WORKLOADS,
      siblings: { siblings: 'listed', rows: [] },
      // WI-1158's eligibility fact rides every answer; these tests bind the
      // diagnostics' rendering, so the default visibility's eligible fact is carried.
      operationsEligible: true,
      selected,
    },
  };
}

function readOf(report: NamedRegistration | null): AppStatusScreenProps['read'] {
  const value: LiveRead<NamedRegistration> = {
    reach: pack.reaches.reached as ClusterReach,
    report,
    at: pack.at,
  };
  return { status: 'ready', value };
}

function renderStatus(read: AppStatusScreenProps['read']) {
  return render(
    <AppStatusScreen
      target="prod-eu"
      registration="web-prod"
      workload="web"
      lastContact={pack.at - 90_000}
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
    />,
  );
}

/** A pod fact with every field the projection carries; `override` omits a field by
 *  passing a key mapped to `undefined`, modelling an old recorded answer whose wire
 *  bytes predate the field. */
function pod(
  name: string,
  overrides: Partial<Record<'startedAt' | 'configFreshness', unknown>> = {},
): PodFact {
  return {
    name,
    phase: 'Running',
    ready: 1,
    containers: 1,
    restarts: 0,
    waiting: null,
    startedAt: undefined,
    configFreshness: undefined,
    ...overrides,
  } as PodFact;
}

/** The full diagnostics fact a live read carries, every field synthetic. */
const DIAGNOSTICS: CrDiagnostics = {
  notReady: {
    reason: 'EnvSecretMissing',
    message:
      'env STRIPE_KEY → secret "appsecret/token": Secret "appsecret" exists but carries no key "token"; env REDIS_URL → secret "appsecret/cache": no key "cache"',
    since: '1999-12-31T23:00:00Z',
  },
  problems: [
    {
      reason: 'ReconcileFailed',
      message: 'render failed: cue export exited 1',
      firstSeen: '2000-01-01T00:00:00Z',
      lastSeen: '2000-01-01T00:05:00Z',
      count: 3,
    },
    {
      reason: 'ReconcileFailed',
      message: 'an old sighting past the CLI live window',
      firstSeen: '1999-12-31T20:00:00Z',
      lastSeen: '1999-12-31T20:00:00Z',
      count: 1,
    },
  ],
  recommendation: {
    entries: [
      { displayKey: 'limits.cpu', target: '500m', uncapped: null },
      { displayKey: 'limits.memory', target: '512Mi', uncapped: '900Mi' },
    ],
    notApplied: 'autoscale off',
  },
  publicUrls: ['https://app.example.com'],
  probes: [
    {
      name: 'liveness',
      disabled: false,
      httpPath: '/healthz',
      port: 8080,
      periodSeconds: 10,
      failureThreshold: 3,
      platformDefault: false,
      derived: false,
    },
    {
      name: 'readiness',
      disabled: false,
      httpPath: null,
      port: 8080,
      periodSeconds: 10,
      failureThreshold: 3,
      platformDefault: true,
      derived: false,
    },
    {
      name: 'startup',
      disabled: false,
      httpPath: '/healthz',
      port: 8080,
      periodSeconds: 5,
      failureThreshold: 60,
      platformDefault: false,
      derived: true,
    },
  ],
  configChangedAt: '1999-12-31T23:00:00Z',
};

const crWith = (overrides: Partial<CrFacts> & Pick<CrFacts, 'cr'>): CrFacts =>
  ({
    phase: 'EnvSecretMissing',
    ...overrides,
  }) as CrFacts;

const readWith = (
  cr: CrFacts,
  pods: PodFact[],
  diagnostics: CrDiagnostics | null | undefined = DIAGNOSTICS,
): AppStatusScreenProps['read'] => {
  const facts: CrFacts = diagnostics === undefined ? cr : ({ ...cr, diagnostics } as CrFacts);
  return readOf(
    found({
      selected: 'read',
      detail: {
        workload: WEB,
        cr: facts,
        pods: { kind: 'listed', pods },
      },
    }),
  );
};

describe('WorkloadDiagnostics on the status screen — the CR advisories (WI-1159)', () => {
  test('the hold names its reason and splits the operator explanation per ref, as warnings', () => {
    renderStatus(readWith(crWith({ cr: 'found' }), [], DIAGNOSTICS));
    expect(screen.getByText('Not ready — EnvSecretMissing:', { exact: false })).toBeDefined();
    expect(
      screen.getByText(
        'env STRIPE_KEY → secret "appsecret/token": Secret "appsecret" exists but carries no key "token"',
        { exact: false },
      ),
    ).toBeDefined();
    expect(screen.getByText(/no key "cache"$/)).toBeDefined();
  });

  test('the ledger line carries reason, the now/ago word, the sighting count and the message', () => {
    renderStatus(readWith(crWith({ cr: 'found' }), [], DIAGNOSTICS));
    // Fresh at this clock (lastSeen five minutes before NOW): reads as now, three sights.
    expect(
      screen.getByText('problem: ReconcileFailed (now, 3x): render failed: cue export exited 1'),
    ).toBeDefined();
    // Past the CLI's live window (4h10m before NOW): the age is the word, not "now".
    expect(
      screen.getByText(
        'problem: ReconcileFailed (4h10m ago): an old sighting past the CLI live window',
      ),
    ).toBeDefined();
  });

  test('the sizing recommendation renders each resource, the uncapped hint and the not-applied reason', () => {
    renderStatus(readWith(crWith({ cr: 'found' }), [], DIAGNOSTICS));
    expect(
      screen.getByText(
        'VPA reco: limits.cpu: 500m, limits.memory: 512Mi · uncapped 900Mi — raise `resources.limits.memory` · not applied — autoscale off',
      ),
    ).toBeDefined();
  });

  test('the public URL is plain text — present, exact, never a link', () => {
    renderStatus(readWith(crWith({ cr: 'found' }), [], DIAGNOSTICS));
    expect(screen.getByText('Public URL: https://app.example.com')).toBeDefined();
    // The standing display policy: no anchors anywhere on this screen.
    expect(document.querySelector('a[href]')).toBeNull();
  });

  test('the probe segments carry target, period, the non-universal budget and the two labels', () => {
    renderStatus(readWith(crWith({ cr: 'found' }), [], DIAGNOSTICS));
    expect(
      screen.getByText(
        'Probes: liveness http /healthz:8080 every 10s, readiness tcp :8080 every 10s (default), startup http /healthz:8080 every 5s, up to 5m (derived)',
      ),
    ).toBeDefined();
  });

  test('a healthy application renders no advisory lines at all', () => {
    renderStatus(
      readWith(crWith({ cr: 'found', phase: 'Ready' }), [], {
        notReady: null,
        problems: [],
        recommendation: null,
        publicUrls: [],
        probes: [],
        configChangedAt: null,
      }),
    );
    expect(screen.queryByText(/Not ready —/)).toBeNull();
    expect(screen.queryByText(/^problem: /)).toBeNull();
    expect(screen.queryByText(/^VPA reco: /)).toBeNull();
    expect(screen.queryByText(/^Public URL: /)).toBeNull();
    expect(screen.queryByText(/^Probes: /)).toBeNull();
  });

  test('an old recorded answer with no diagnostics field says unavailable, never healthy', () => {
    // The pre-WI-1159 wire shape: no `diagnostics` key at all.
    const cr = { cr: 'found', phase: 'Ready' } as CrFacts;
    renderStatus(
      readOf(
        found({
          selected: 'read',
          detail: {
            workload: WEB,
            cr,
            pods: { kind: 'listed', pods: [] },
          },
        }),
      ),
    );
    expect(
      screen.getByText(
        'The read carried no diagnostics for this workload, so its CR status details are unavailable.',
      ),
    ).toBeDefined();
    expect(screen.queryByText(/Not ready —/)).toBeNull();
  });
});

describe('WorkloadDiagnostics on the status screen — image resolution time (WI-1159)', () => {
  test('the tracked tag and digest sentence gains the parsed resolution age', () => {
    const cr = crWith({
      cr: 'found',
      image: {
        tag: 'ghcr.io/acme/web:live',
        resolved: 'ghcr.io/acme/web@sha256:abcd',
        resolvedAt: '2000-01-01T00:08:30Z',
      },
    });
    renderStatus(readWith(cr, []));
    // 90s before NOW: the CLI's shorthand, never rounded to 2m.
    expect(
      screen.getByText(
        'The CR tracks ghcr.io/acme/web:live, resolved to ghcr.io/acme/web@sha256:abcd (resolved 1m ago).',
      ),
    ).toBeDefined();
  });

  test('an unparseable resolution stamp drops the age, never the resolution', () => {
    const cr = crWith({
      cr: 'found',
      image: {
        tag: 'ghcr.io/acme/web:live',
        resolved: 'ghcr.io/acme/web@sha256:abcd',
        resolvedAt: 'not-a-time',
      },
    });
    renderStatus(readWith(cr, []));
    expect(
      screen.getByText(
        'The CR tracks ghcr.io/acme/web:live, resolved to ghcr.io/acme/web@sha256:abcd.',
      ),
    ).toBeDefined();
  });

  test('an old answer with no image facts renders no image line', () => {
    renderStatus(readWith(crWith({ cr: 'found' }), []));
    expect(screen.queryByText(/The CR tracks /)).toBeNull();
  });
});

describe('WorkloadDiagnostics on the status screen — pod age and freshness (WI-1159)', () => {
  test('each pod ages its own start stamp by the page clock and says its freshness state', () => {
    const pods = [
      pod('web-old', { startedAt: '1999-12-31T23:40:00Z', configFreshness: 'old' }),
      pod('web-same', { startedAt: '1999-12-31T23:00:00Z', configFreshness: 'current' }),
      pod('web-new'),
    ];
    const first = renderStatus(readWith(crWith({ cr: 'found' }), pods));
    const table = screen.getByRole('table', { name: 'Pods' });
    const rows = within(table).getAllByRole('row');
    const texts = rows.map((row) => row.textContent ?? '');
    // 30m before NOW.
    expect(texts.some((t) => t.includes('web-old') && t.includes('30m'))).toBe(true);
    // 1h10m before NOW, and the three states are three distinct words.
    expect(texts.some((t) => t.includes('web-same') && t.includes('1h10m'))).toBe(true);
    expect(texts.some((t) => t.includes('web-old') && t.includes('old config'))).toBe(true);
    expect(texts.some((t) => t.includes('web-same') && t.includes('current'))).toBe(true);
    // No start stamp (an old recorded answer's shape): `?` age, unknown freshness.
    expect(texts.some((t) => t.includes('web-new') && t.includes('?'))).toBe(true);
    expect(texts.some((t) => t.includes('web-new') && t.includes('unknown'))).toBe(true);
    // An unparseable stamp is unknown too — the raw stamp text is never echoed back.
    first.unmount();
    const garbled = renderStatus(
      readWith(crWith({ cr: 'found' }), [pod('web-x', { startedAt: 'also not a stamp' })]),
    );
    expect(screen.queryByText('also not a stamp')).toBeNull();
    const table2 = screen.getByRole('table', { name: 'Pods' });
    const rows2 = within(table2).getAllByRole('row');
    expect(rows2.some((row) => (row.textContent ?? '').includes('web-x'))).toBe(true);
    garbled.unmount();
  });

  test('the rotation note rides only when at least one pod is old, and words the mechanism', () => {
    const staleOnly = [
      pod('web-a', { startedAt: '1999-12-31T20:00:00Z', configFreshness: 'old' }),
      pod('web-b', { startedAt: '1999-12-31T23:00:00Z', configFreshness: 'current' }),
    ];
    const first = render(
      <AppStatusScreen
        target="prod-eu"
        registration="web-prod"
        workload="web"
        lastContact={pack.at - 90_000}
        now={NOW}
        actions={actions()}
        read={readWith(crWith({ cr: 'found' }), staleOnly)}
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
      screen.getByText(/Some pods started before this application's secrets last changed/),
    ).toBeDefined();
    first.unmount();

    // Same-second and unknown pods are NOT old: no note.
    renderStatus(
      readWith(crWith({ cr: 'found' }), [
        pod('web-c', { configFreshness: 'current' }),
        pod('web-d', { configFreshness: 'unknown' }),
      ]),
    );
    expect(screen.queryByText(/Some pods started before/)).toBeNull();
  });

  test('a refused pod read says so and keeps the CR facts; no freshness is invented', () => {
    renderStatus(
      readOf(
        found({
          selected: 'read',
          detail: {
            workload: WEB,
            cr: { ...crWith({ cr: 'found' }), diagnostics: DIAGNOSTICS } as CrFacts,
            pods: { kind: 'failed', reason: 'forbidden' },
          },
        }),
      ),
    );
    expect(screen.getByText(/The pod read was refused/)).toBeDefined();
    expect(screen.queryByText(/old config/)).toBeNull();
    expect(screen.getByText(/Not ready — EnvSecretMissing/)).toBeDefined();
  });
});

describe('WorkloadDiagnostics — the pure words, pinned (WI-1159)', () => {
  test('humanizeSeconds is exact, never rounded', () => {
    expect(humanizeSeconds(30)).toBe('30s');
    expect(humanizeSeconds(90)).toBe('1m30s');
    expect(humanizeSeconds(300)).toBe('5m');
    expect(humanizeSeconds(3600)).toBe('1h');
    expect(humanizeSeconds(5400)).toBe('1h30m');
    expect(humanizeSeconds(0)).toBe('0s');
    expect(humanizeSeconds(-5)).toBe('-5s');
  });

  test('formatPodAge uses the kubectl shorthand and echoes an unparseable stamp', () => {
    const now = Date.parse('2000-01-01T00:10:00Z');
    expect(formatPodAge('2000-01-01T00:09:15Z', now)).toBe('45s');
    expect(formatPodAge('2000-01-01T00:08:30Z', now)).toBe('1m');
    expect(formatPodAge('2000-01-01T00:00:00Z', now)).toBe('10m');
    expect(formatPodAge('1999-12-31T23:10:00Z', now)).toBe('1h');
    expect(formatPodAge('1999-12-31T23:11:00Z', now)).toBe('59m');
    expect(formatPodAge('1999-12-31T12:10:00Z', now)).toBe('12h');
    expect(formatPodAge('1999-12-31T00:00:00Z', now)).toBe('1d');
    expect(formatPodAge('1999-12-30T23:00:00Z', now)).toBe('1d1h');
    expect(formatPodAge('nope', now)).toBe('nope');
  });

  test('probeWords names the budget only when the threshold is not the universal 3', () => {
    expect(
      probeWords({
        name: 'startup',
        disabled: false,
        httpPath: '/healthz',
        port: 8080,
        periodSeconds: 5,
        failureThreshold: 60,
        platformDefault: false,
        derived: true,
      }),
    ).toBe('startup http /healthz:8080 every 5s, up to 5m (derived)');
    expect(
      probeWords({
        name: 'readiness',
        disabled: false,
        httpPath: null,
        port: 8080,
        periodSeconds: 10,
        failureThreshold: 3,
        platformDefault: true,
        derived: false,
      }),
    ).toBe('readiness tcp :8080 every 10s (default)');
    expect(
      probeWords({
        name: 'liveness',
        disabled: true,
        httpPath: null,
        port: null,
        periodSeconds: null,
        failureThreshold: null,
        platformDefault: false,
        derived: false,
      }),
    ).toBe('liveness disabled');
  });
});
