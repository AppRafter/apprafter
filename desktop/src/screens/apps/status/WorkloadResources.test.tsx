// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The workload resources card on the ordinary status screen (WI-1160), over the typed
// VALUES: the Services rows (the CLI's cells for word), the ResourceClaims rows with
// their READY cell (`?` when the claim wrote no verdict — never a measured false) and
// the CLI's richer not-Ready why under the row, and the secret bindings as ENV →
// SECRET/KEY (scope) — names only, no value anywhere. The three answers stay three:
// `undefined` (an old recorded answer, or a missing/refused CR for the bindings) is
// UNAVAILABLE and never "none"; `listed` with zero rows is the measured-empty fact;
// `failed` is the typed refusal, worded by its classified kind with no cluster text.
// The unrelated-claim exclusion is the core read's own tested rule; the card renders
// only what that read surfaced.
import { describe, expect, test } from 'bun:test';
import { render, screen, within } from '@testing-library/react';
import type { ClaimAdvisory } from '../../../ipc/generated/ClaimAdvisory';
import type { KubeErrorKind } from '../../../ipc/generated/KubeErrorKind';
import type { ResourceClaimFact } from '../../../ipc/generated/ResourceClaimFact';
import type { SecretRefFact } from '../../../ipc/generated/SecretRefFact';
import type { ServiceFacts } from '../../../ipc/generated/ServiceFacts';
import type { WorkloadDetail } from '../../../ipc/generated/WorkloadDetail';
import {
  claimReadyCell,
  claimRemedyLines,
  claimWords,
  humaniseRelative,
  reconcileActiveWords,
  secretRefWords,
  serviceWords,
  WorkloadResources,
} from './WorkloadResources';

const WEB: WorkloadDetail['workload'] = { namespace: 'team', name: 'web' };
/** The fixed now the ages are pinned against: 2000-01-01T00:10:00Z in ms. */
const NOW = Date.parse('2000-01-01T00:10:00Z');

/** A minimal detail whose facts are all absent — the OLDER answer's shape. */
function detail(facts: Partial<WorkloadDetail>): WorkloadDetail {
  return {
    workload: WEB,
    cr: { cr: 'found', phase: 'Ready' },
    pods: { kind: 'listed', pods: [] },
    ...facts,
  };
}

const LISTED_SERVICES: ServiceFacts = {
  kind: 'listed',
  services: [
    {
      name: 'web',
      type: 'LoadBalancer',
      clusterIp: '10.0.0.9',
      ports: ['8080/TCP', '9090/UDP'],
    },
    { name: 'web-headless', type: 'ClusterIP', clusterIp: '-', ports: [] },
  ],
};

const CLAIM: ResourceClaimFact = {
  name: 'web-db',
  provider: 'pg',
  ready: true,
  scheduled: true,
  notReady: null,
  advisories: [],
  reconcileTimeout: null,
  secretRef: 'web-db-conn',
  backing: null,
  size: '5.0 GB / 10 GB (50%)',
};

const ADVISORY: ClaimAdvisory = {
  type: 'JetstreamBudget',
  message: 'budget 80% used; reduce consumers',
};

const NOT_READY_CLAIM: ResourceClaimFact = {
  name: 'web-vol',
  provider: 'disk',
  ready: null,
  scheduled: false,
  notReady: {
    reason: 'CapacityBound',
    message: 'waiting on vg capacity; retry token Bearer [redacted] withheld',
  },
  advisories: [ADVISORY],
  reconcileTimeout: {
    state: 'active',
    at: '2000-01-01T00:05:00Z',
    deadline_secs: 300,
  },
  secretRef: null,
  backing: null,
  size: null,
};

const BINDINGS: SecretRefFact[] = [
  { env: 'DATABASE_URL', secret: 'web-db-conn', key: 'url', scope: 'base' },
  { env: 'STRIPE_KEY', secret: 'stripe', key: 'secret_key', scope: 'prod' },
];

describe('WorkloadResources words', () => {
  test('a service row is the CLI cells for word, ports joined, an empty ports list said', () => {
    expect(serviceWords('web', 'LoadBalancer', '10.0.0.9', ['8080/TCP', '9090/UDP'])).toBe(
      'web LoadBalancer 10.0.0.9 8080/TCP, 9090/UDP',
    );
    expect(serviceWords('web-headless', 'ClusterIP', '-', [])).toBe('web-headless ClusterIP -');
  });

  test('a claim READY cell is true/false when written and ? when absent — never a measured false', () => {
    expect(claimReadyCell(true)).toBe('true');
    expect(claimReadyCell(false)).toBe('false');
    expect(claimReadyCell(null)).toBe('?');
    expect(claimReadyCell(undefined)).toBe('?');
    expect(claimWords(CLAIM)).toBe(
      'web-db pg ready true scheduled true backing — size 5.0 GB / 10 GB (50%) secret web-db-conn',
    );
  });

  test('the not-Ready why, each firing advisory, and the ACTIVE reconcile timeout render under the row', () => {
    // NOW is 2000-01-01T00:10:00Z below; the fixture's stamp is 00:05 — `5 minutes ago`.
    const lines = claimRemedyLines(NOT_READY_CLAIM, NOW);
    expect(lines).toEqual([
      'web-vol — CapacityBound:',
      'waiting on vg capacity',
      'retry token Bearer [redacted] withheld',
      // The advisory: the other FIRING condition, split at its "; " join.
      'web-vol — JetstreamBudget:',
      'budget 80% used',
      'reduce consumers',
      // The ACTIVE timeout: the CLI's own line, aged against the page's clock, the
      // "; " join split — the operator's actionable remedy.
      'web-vol — Reconcile:',
      'last timed out 5 minutes ago (did not finish within 300s)',
      'the operator retries on its own',
    ]);
    expect(claimRemedyLines(CLAIM, NOW)).toEqual([]);
    const emptyMessage: ResourceClaimFact = {
      ...NOT_READY_CLAIM,
      notReady: { reason: 'X', message: '' },
    };
    // An empty not-Ready message drops (the CLI's filter); the rest still render.
    expect(claimRemedyLines(emptyMessage, NOW)[0]).toBe('web-vol — JetstreamBudget:');
  });

  test('the reconcile words are the CLI line, and stale/resolved render nothing', () => {
    expect(reconcileActiveWords('2000-01-01T00:05:00Z', 300, NOW)).toBe(
      'last timed out 5 minutes ago (did not finish within 300s); the operator retries on its own',
    );
    expect(reconcileActiveWords('2000-01-01T00:05:00Z', null, NOW)).toBe(
      'last timed out 5 minutes ago; the operator retries on its own',
    );
    expect(reconcileActiveWords('not-a-stamp', null, NOW)).toBe(
      'last timed out unknown; the operator retries on its own',
    );
    // humaniseRelative is the CLI's `cli_core::timefmt`, word for word.
    expect(humaniseRelative(NOW, NOW)).toBe('just now');
    expect(humaniseRelative(NOW, NOW - 90_000)).toBe('2 minutes ago');
    expect(humaniseRelative(NOW, NOW - 3 * 3600_000)).toBe('3 hours ago');
    expect(humaniseRelative(NOW, NOW - 5 * 86_400_000)).toBe('5 days ago');
    const resolved: ResourceClaimFact = { ...CLAIM, reconcileTimeout: { state: 'resolved' } };
    const stale: ResourceClaimFact = { ...CLAIM, reconcileTimeout: { state: 'stale' } };
    // The CLI's hidden verdicts: no line, never an active remedy.
    expect(claimRemedyLines(resolved, NOW)).toEqual([]);
    expect(claimRemedyLines(stale, NOW)).toEqual([]);
  });

  test('a secret binding is the env, the SECRET/KEY names and the scope — no value anywhere', () => {
    // A validated tuple fixture: exactly the two bindings, each a SecretRefFact —
    // no non-null assertions, no `undefined` in the cell.
    const bindings: readonly [SecretRefFact, SecretRefFact] = [
      { env: 'DATABASE_URL', secret: 'web-db-conn', key: 'url', scope: 'base' },
      { env: 'STRIPE_KEY', secret: 'stripe', key: 'secret_key', scope: 'prod' },
    ];
    expect(secretRefWords(bindings[0])).toBe('DATABASE_URL web-db-conn/url (base)');
    expect(secretRefWords(bindings[1])).toBe('STRIPE_KEY stripe/secret_key (prod)');
  });
});

describe('WorkloadResources card', () => {
  test('the measured facts render as structured tables: services, claims, bindings', () => {
    render(
      <WorkloadResources
        now={NOW}
        detail={detail({
          services: LISTED_SERVICES,
          claims: { kind: 'listed', claims: [CLAIM, NOT_READY_CLAIM] },
          secretRefs: BINDINGS,
        })}
      />,
    );
    const servicesTable = screen.getByRole('table', { name: 'Services' });
    expect(within(servicesTable).getByText('web')).toBeTruthy();
    expect(within(servicesTable).getByText('LoadBalancer')).toBeTruthy();
    expect(within(servicesTable).getByText('10.0.0.9')).toBeTruthy();
    expect(within(servicesTable).getByText('8080/TCP, 9090/UDP')).toBeTruthy();
    expect(within(servicesTable).getByText('web-headless')).toBeTruthy();
    expect(within(servicesTable).getByText('ClusterIP')).toBeTruthy();

    const claimsTable = screen.getByRole('table', { name: 'Resource claims' });
    expect(within(claimsTable).getByText('web-db')).toBeTruthy();
    expect(within(claimsTable).getByText('5.0 GB / 10 GB (50%)')).toBeTruthy();
    // Short columns set explicit <col> widths while Secret remains unconstrained; cells expose titles.
    const colWidths = Array.from(claimsTable.querySelectorAll('colgroup col')).map(
      (col) => (col as HTMLTableColElement).style.width,
    );
    expect(colWidths).toEqual(['140px', '92px', '60px', '86px', '88px', '112px', '']);
    const readyRow = within(claimsTable).getByText('web-db').closest('tr') as HTMLElement;
    const claimCells = within(readyRow).getAllByRole('cell');
    expect(claimCells[0]?.getAttribute('title')).toBe('web-db');
    expect(claimCells[6]?.getAttribute('title')).toBe('web-db-conn');
    // The absent verdict reads ?, and the richer why sits under the table.
    const notReadyRow = within(claimsTable).getByText('web-vol').closest('tr') as HTMLElement;
    expect(within(notReadyRow).getByText('?')).toBeTruthy();
    expect(screen.getByText('web-vol — CapacityBound:')).toBeTruthy();
    expect(screen.getByText('waiting on vg capacity')).toBeTruthy();

    const secretsTable = screen.getByRole('table', { name: 'Secret bindings' });
    expect(within(secretsTable).getByText('DATABASE_URL')).toBeTruthy();
    expect(within(secretsTable).getByText('web-db-conn/url')).toBeTruthy();
    expect(within(secretsTable).getByText('STRIPE_KEY')).toBeTruthy();
    expect(within(secretsTable).getByText('stripe/secret_key')).toBeTruthy();
  });

  test('a measured-empty list is the none fact, distinct from a refusal', () => {
    render(
      <WorkloadResources
        now={NOW}
        detail={detail({
          services: { kind: 'listed', services: [] },
          claims: { kind: 'listed', claims: [] },
          secretRefs: [],
        })}
      />,
    );
    expect(screen.getByText(/No services for this workload in team/)).toBeTruthy();
    expect(screen.getByText(/No resource claims — the application declares no needs/)).toBeTruthy();
    expect(screen.getByText('The application declares no secret bindings.')).toBeTruthy();
  });

  test('a 403 refusal is worded per fact, carries no cluster text, and blanks nothing else', () => {
    const forbidden: KubeErrorKind = 'forbidden';
    render(
      <WorkloadResources
        now={NOW}
        detail={detail({
          services: { kind: 'failed', reason: forbidden },
          claims: { kind: 'failed', reason: forbidden },
          secretRefs: BINDINGS,
        })}
      />,
    );
    expect(screen.getByText(/Services: the cluster refused the read \(forbidden\)/)).toBeTruthy();
    expect(
      screen.getByText(/Resource claims: the cluster refused the read \(forbidden\)/),
    ).toBeTruthy();
    // The bindings came from the ALREADY-READ CR: they survive both refusals.
    const secretsTable = screen.getByRole('table', { name: 'Secret bindings' });
    expect(within(secretsTable).getByText('DATABASE_URL')).toBeTruthy();
    expect(within(secretsTable).getByText('web-db-conn/url')).toBeTruthy();
    const body = document.body.textContent ?? '';
    expect(body).not.toContain('Error from server');
    expect(body).not.toContain('kubectl');
  });

  test('an old answer (fields absent) says unavailable and never reads as none — a missing or refused CR never says "no secret bindings"', () => {
    render(<WorkloadResources detail={detail({})} now={NOW} />);
    expect(screen.getByText(/The read carried no services fact for this workload/)).toBeTruthy();
    expect(screen.getByText(/The read carried no claims fact for this workload/)).toBeTruthy();
    expect(
      screen.getByText(
        /The CR's secret bindings are unavailable — the CR was missing or its read was refused/,
      ),
    ).toBeTruthy();
    // And the none-words never appear for the unavailable answers.
    const body = document.body.textContent ?? '';
    expect(body).not.toContain('declares no secret bindings');
    expect(body).not.toContain('No services for this workload');
  });
});
