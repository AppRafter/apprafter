// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The selected workload's own resources (WI-1160): the typed facts behind what
// `apprafter app status` renders after the pods — the workload's Services (the CLI's
// NAME/TYPE/CLUSTER-IP/PORTS cells), the ResourceClaims the application itself owns
// (the CLI's PROVIDER/READY/SCHEDULED/BACKING/SIZE/SECRET cells and the richer
// not-Ready why the CLI renders under its table), and the `secret:"<name>/<key>"`
// bindings the already-read CR declares (ENV → SECRET/KEY and the binding's scope —
// names only; no Secret is read and no value is fetched anywhere). Everything renders
// as plain React text nodes under the screen's standing display policy: never a link,
// never fetched, never a probe.
//
// The three answers stay three answers, per fact:
//  · `undefined` — an old recorded answer (no field on the wire) or a read that was
//    never asked (a missing or refused CR for the secret bindings): UNAVAILABLE, said
//    as such, never read as "none".
//  · `listed` with zero rows — the measured-empty fact (the CLI's "(none …)" line).
//  · `failed` — the cluster's typed refusal, worded by its classified kind.
// A claim with no `status.ready` reads `?`, never a measured false; the CLI's richer
// not-Ready reason renders under the row when the claim's own condition carries one.
import type { ReactNode } from 'react';
import { Card } from '../../../components/Card';
import { type DataColumn, DataTable, type SortState } from '../../../components/DataTable';
import type { ClaimFacts } from '../../../ipc/generated/ClaimFacts';
import type { ResourceClaimFact } from '../../../ipc/generated/ResourceClaimFact';
import type { SecretRefFact } from '../../../ipc/generated/SecretRefFact';
import type { ServiceFact } from '../../../ipc/generated/ServiceFact';
import type { ServiceFacts } from '../../../ipc/generated/ServiceFacts';
import type { WorkloadDetail } from '../../../ipc/generated/WorkloadDetail';

const noteStyle = { margin: 0 } as const;
const faintStyle = { margin: 0, color: 'var(--fg-faint)', fontSize: 12 } as const;
const warnStyle = { margin: 0, color: 'var(--warn)' } as const;

/** The classified refusal as the caller's words: the kind the wire carries, nothing
 *  more — no stderr, no URL, no cluster text (the roll-up's rule B5). */
const kindWords = (reason: string): string =>
  reason === 'forbidden'
    ? 'the cluster refused the read (forbidden)'
    : `the cluster did not answer the read (${reason})`;

/** One Service's row, the CLI's cells for word: `web LoadBalancer 10.0.0.9 8080/TCP,
 *  9090/UDP`. An empty ports list is a fact (a headless Service), not an omission. */
export const serviceWords = (
  name: string,
  type_: string,
  clusterIp: string,
  ports: readonly string[],
): string => `${name} ${type_} ${clusterIp}${ports.length > 0 ? ` ${ports.join(', ')}` : ''}`;

/** One claim's READY cell: `true`/`false` when the claim's own verdict is written;
 *  `?` when it is not — an absent verdict is unavailable, never a measured false. */
export const claimReadyCell = (ready: boolean | null | undefined): string =>
  ready === true ? 'true' : ready === false ? 'false' : '?';

/** One claim's row, the CLI's cells for word; a `—` cell is the typed `null` (the
 *  unreported answer), never a fabricated value. */
export const claimWords = (c: ResourceClaimFact): string => {
  const provider = c.provider ?? '—';
  const secret = c.secretRef ?? '-';
  const backing = c.backing ?? '—';
  const size = c.size ?? '—';
  return `${c.name} ${provider} ready ${claimReadyCell(c.ready)} scheduled ${c.scheduled ? 'true' : 'false'} backing ${backing} size ${size} secret ${secret}`;
};

/** The CLI's `humanise_relative` (`cli_core::timefmt`), word for word: `just now`,
 *  `2 minutes ago`, `3 hours ago`, `5 days ago`, `in 3 minutes` — sub-minute precision
 *  is noise on a platform event, and 90 seconds reads as `2 minutes ago` because the
 *  reader is placing the event, not measuring it. */
export const humaniseRelative = (nowMs: number, atMs: number): string => {
  const secs = Math.trunc((nowMs - atMs) / 1000);
  const abs = Math.abs(secs);
  const inPast = secs >= 0;
  if (abs < 45) return inPast ? 'just now' : 'in a few seconds';
  let unit: string;
  let value: number;
  if (abs < 90) {
    unit = 'minute';
    value = 1;
  } else if (abs < 60 * 60) {
    unit = 'minute';
    value = Math.round(abs / 60);
  } else if (abs < 60 * 60 * 2) {
    unit = 'hour';
    value = 1;
  } else if (abs < 60 * 60 * 24) {
    unit = 'hour';
    value = Math.round(abs / 3600);
  } else if (abs < 60 * 60 * 24 * 2) {
    unit = 'day';
    value = 1;
  } else if (abs < 60 * 60 * 24 * 30) {
    unit = 'day';
    value = Math.round(abs / 86400);
  } else if (abs < 60 * 60 * 24 * 60) {
    unit = 'month';
    value = 1;
  } else if (abs < 60 * 60 * 24 * 365) {
    unit = 'month';
    value = Math.round(abs / 2_592_000);
  } else if (abs < 60 * 60 * 24 * 365 * 2) {
    unit = 'year';
    value = 1;
  } else {
    unit = 'year';
    value = Math.round(abs / 31_536_000);
  }
  const plural = value === 1 ? '' : 's';
  return inPast ? `${value} ${unit}${plural} ago` : `in ${value} ${unit}${plural}`;
};

/** The active timeout's words, the CLI's `timeout_summary` line for word:
 *  `last timed out 2 minutes ago (did not finish within 300s); the operator retries on
 *  its own` — the age against the page's clock (B62: the fact carries the stamp, the
 *  client owns its now). */
export const reconcileActiveWords = (
  at: string,
  deadlineSecs: number | null | undefined,
  nowMs: number,
): string => {
  const parsed = Date.parse(at);
  const ago = Number.isNaN(parsed) ? 'unknown' : humaniseRelative(nowMs, parsed);
  const within =
    deadlineSecs !== null && deadlineSecs !== undefined
      ? ` (did not finish within ${deadlineSecs}s)`
      : '';
  return `last timed out ${ago}${within}; the operator retries on its own`;
};

/** One claim's under-row lines (the CLI's `claim_detail_lines` shape), split at the
 *  "; " joins one per line — unreadable at three items as one line, the same split the
 *  CLI makes. A multiline remedy rides WHOLE, never summarised. */
const detailLines = (claim: string, label: string, message: string): ReactNode[] => {
  const parts = message.split('; ').filter((p) => p.trim() !== '');
  const lead = `${claim} — ${label}:`;
  return parts.length <= 1 ? [`${lead} ${message}`] : [lead, ...parts.map((p) => p)];
};

/** One claim's under-row facts: the not-Ready why, each firing advisory, and the
 *  reconcile verdict — the ACTIVE timeout as the remedy (the CLI's `Reconcile:` line,
 *  aged against the page's clock); STALE and RESOLVED are the CLI's hidden verdicts
 *  and render nothing, exactly as the CLI extraction leaves them. */
export const claimRemedyLines = (c: ResourceClaimFact, nowMs: number): ReactNode[] => {
  const out: ReactNode[] = [];
  const nr = c.notReady;
  if (nr !== null && nr !== undefined && nr.message !== '') {
    out.push(...detailLines(c.name, nr.reason, nr.message));
  }
  for (const advisory of c.advisories) {
    out.push(...detailLines(c.name, advisory.type, advisory.message));
  }
  const rt = c.reconcileTimeout;
  if (rt !== null && rt !== undefined && rt.state === 'active') {
    out.push(
      ...detailLines(c.name, 'Reconcile', reconcileActiveWords(rt.at, rt.deadline_secs, nowMs)),
    );
  }
  // `stale`/`resolved`: the CLI says nothing, and so does the card.
  return out;
};

/** One secret binding's words, the CLI's table cells: `DATABASE_URL web-db-conn/url
 *  (base)` — the env var, the SECRET/KEY names and the scope. A key name is not
 *  secret material; no value exists anywhere in this fact. */
export const secretRefWords = (b: SecretRefFact): string =>
  `${b.env} ${b.secret}/${b.key} (${b.scope})`;

const NO_SORT: SortState = { column: 'name', direction: 'ascending' };
const KEEP_SORT = (): void => undefined;

const SERVICE_COLUMNS: readonly DataColumn<ServiceFact>[] = [
  {
    id: 'name',
    header: 'Name',
    title: (s) => s.name,
    cell: (s) => <span className="mono">{s.name}</span>,
  },
  { id: 'type', header: 'Type', width: '120px', title: (s) => s.type, cell: (s) => s.type },
  {
    id: 'clusterIp',
    header: 'Cluster IP',
    width: '140px',
    title: (s) => s.clusterIp,
    cell: (s) => <span className="mono">{s.clusterIp}</span>,
  },
  {
    id: 'ports',
    header: 'Ports',
    title: (s) => (s.ports.length > 0 ? s.ports.join(', ') : undefined),
    cell: (s) => <span className="mono">{s.ports.length > 0 ? s.ports.join(', ') : '—'}</span>,
  },
];

const CLAIM_COLUMNS: readonly DataColumn<ResourceClaimFact>[] = [
  {
    id: 'name',
    header: 'Name',
    width: '140px',
    title: (c) => c.name,
    cell: (c) => <span className="mono">{c.name}</span>,
  },
  {
    id: 'provider',
    header: 'Provider',
    width: '92px',
    title: (c) => c.provider ?? undefined,
    cell: (c) => c.provider ?? '—',
  },
  {
    id: 'ready',
    header: 'Ready',
    width: '60px',
    title: (c) => claimReadyCell(c.ready),
    cell: (c) => claimReadyCell(c.ready),
  },
  {
    id: 'scheduled',
    header: 'Scheduled',
    width: '86px',
    title: (c) => (c.scheduled ? 'true' : 'false'),
    cell: (c) => (c.scheduled ? 'true' : 'false'),
  },
  {
    id: 'backing',
    header: 'Backing',
    width: '88px',
    title: (c) => c.backing ?? undefined,
    cell: (c) => <span className="mono">{c.backing ?? '—'}</span>,
  },
  {
    id: 'size',
    header: 'Size',
    width: '112px',
    title: (c) => c.size ?? undefined,
    cell: (c) => <span className="mono">{c.size ?? '—'}</span>,
  },
  {
    id: 'secret',
    header: 'Secret',
    title: (c) => c.secretRef ?? undefined,
    cell: (c) => <span className="mono">{c.secretRef ?? '-'}</span>,
  },
];

const SECRET_COLUMNS: readonly DataColumn<SecretRefFact>[] = [
  {
    id: 'env',
    header: 'Variable',
    width: '32%',
    title: (b) => b.env,
    cell: (b) => <span className="mono">{b.env}</span>,
  },
  {
    id: 'source',
    header: 'Secret / Key',
    title: (b) => `${b.secret}/${b.key}`,
    cell: (b) => <span className="mono">{`${b.secret}/${b.key}`}</span>,
  },
  { id: 'scope', header: 'Scope', width: '120px', title: (b) => b.scope, cell: (b) => b.scope },
];

/** One fact's three-state Card: unavailable (`undefined`) vs measured-empty (`listed`
 *  with zero rows) vs refused (`failed`) vs the structured table — each its own words,
 *  never folded together. */
function ResourceCard({
  label,
  count,
  fact,
  emptyWords,
  unavailableWords,
  children,
}: {
  label: string;
  count?: number | undefined;
  fact: { kind: 'listed' | 'failed'; reason?: string } | null | undefined;
  emptyWords: string;
  unavailableWords: string;
  children: ReactNode;
}): ReactNode {
  return (
    <Card title={label} note={count !== undefined ? String(count) : undefined}>
      {fact === undefined || fact === null ? (
        <p style={faintStyle} role="note">
          {unavailableWords}
        </p>
      ) : fact.kind === 'failed' ? (
        <p style={warnStyle} role="note">
          {label}: {kindWords(fact.reason ?? 'unknown')} — the facts are unavailable.
        </p>
      ) : count === 0 ? (
        <p style={noteStyle} role="note">
          {emptyWords}
        </p>
      ) : (
        children
      )}
    </Card>
  );
}

/** The selected workload's resources block (WI-1160), rendered as Cards + DataTables:
 *  Services, ResourceClaims, and Secret bindings. Each block independently says which of
 *  the three answers it carries; a refusal of one never blanks the others, and a denied
 *  or missing CR never reads as "no secret bindings". */
export function WorkloadResources({
  detail,
  now,
}: {
  detail: WorkloadDetail;
  now: number;
}): ReactNode {
  const services: ServiceFacts | null | undefined = detail.services;
  const claims: ClaimFacts | null | undefined = detail.claims;
  const secretRefs = detail.secretRefs;
  const ns = detail.workload.namespace ?? 'unknown';
  const serviceRows = services?.kind === 'listed' ? services.services : [];
  const claimRows = claims?.kind === 'listed' ? claims.claims : [];
  const claimRemedies = claimRows.flatMap((c) => claimRemedyLines(c, now));
  const seenCounts = new Map<string, number>();

  return (
    <div style={{ display: 'grid', gap: 14 }}>
      <ResourceCard
        label="Services"
        count={services?.kind === 'listed' ? serviceRows.length : undefined}
        fact={services}
        emptyWords={`No services for this workload in ${ns} — the application's spec.expose may be omitted, so the operator renders none.`}
        unavailableWords="The read carried no services fact for this workload, so its Services are unavailable."
      >
        <DataTable<ServiceFact>
          label="Services"
          columns={SERVICE_COLUMNS}
          rows={serviceRows}
          rowKey={(s) => `${s.name}/${s.type}/${s.clusterIp}`}
          sort={NO_SORT}
          onSort={KEEP_SORT}
          empty="No services listed."
        />
      </ResourceCard>

      <ResourceCard
        label="Resource claims"
        count={claims?.kind === 'listed' ? claimRows.length : undefined}
        fact={claims}
        emptyWords="No resource claims — the application declares no needs.* resources."
        unavailableWords="The read carried no claims fact for this workload, so its resource claims are unavailable."
      >
        <div style={{ display: 'grid', gap: 8 }}>
          <DataTable<ResourceClaimFact>
            label="Resource claims"
            columns={CLAIM_COLUMNS}
            rows={claimRows}
            rowKey={(c) => `${c.name}/${c.provider ?? '?'}`}
            sort={NO_SORT}
            onSort={KEEP_SORT}
            empty="No resource claims listed."
          />
          {claimRemedies.length > 0 && (
            <ul style={{ display: 'grid', gap: 4, margin: 0, padding: 0, listStyle: 'none' }}>
              {claimRemedies.map((line) => {
                const text = String(line);
                const seen = seenCounts.get(text) ?? 0;
                seenCounts.set(text, seen + 1);
                const key = seen === 0 ? text : `${text}#${seen}`;
                return (
                  <li key={key} className="app-wrap-text">
                    {line}
                  </li>
                );
              })}
            </ul>
          )}
        </div>
      </ResourceCard>

      <ResourceCard
        label="Secret bindings"
        count={secretRefs !== undefined && secretRefs !== null ? secretRefs.length : undefined}
        fact={
          // The bindings are only asked of a CR that was read; a missing or refused CR
          // (or an old answer without the field) is unavailable — NEVER "none".
          secretRefs === undefined || secretRefs === null ? undefined : { kind: 'listed' as const }
        }
        emptyWords="The application declares no secret bindings."
        unavailableWords="The CR's secret bindings are unavailable — the CR was missing or its read was refused, or the answer predates this fact."
      >
        <DataTable<SecretRefFact>
          label="Secret bindings"
          columns={SECRET_COLUMNS}
          rows={secretRefs ?? []}
          rowKey={(b) => `${b.env}/${b.secret}/${b.key}/${b.scope}`}
          sort={NO_SORT}
          onSort={KEEP_SORT}
          empty="No secret bindings listed."
        />
      </ResourceCard>
    </div>
  );
}
