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
import type { ClaimFacts } from '../../../ipc/generated/ClaimFacts';
import type { ResourceClaimFact } from '../../../ipc/generated/ResourceClaimFact';
import type { SecretRefFact } from '../../../ipc/generated/SecretRefFact';
import type { ServiceFacts } from '../../../ipc/generated/ServiceFacts';
import type { WorkloadDetail } from '../../../ipc/generated/WorkloadDetail';

const noteStyle = { margin: 0 } as const;
const faintStyle = { margin: 0, color: 'var(--fg-faint)', fontSize: 12 } as const;
const warnStyle = { margin: 0, color: 'var(--fg-warn, #b58900)' } as const;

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

/** One fact's three-state block: unavailable (`undefined`) vs measured-empty (`listed`
 *  with zero rows) vs refused (`failed`) vs the rows themselves — each its own words,
 *  never folded together. */
function FactBlock({
  label,
  fact,
  emptyWords,
  unavailableWords,
  rowWords,
}: {
  label: string;
  fact: { kind: 'listed' | 'failed'; reason?: string } | null | undefined;
  emptyWords: string;
  unavailableWords: string;
  rowWords: () => ReactNode[];
}): ReactNode {
  if (fact === undefined || fact === null) {
    return (
      <p style={faintStyle} role="note">
        {unavailableWords}
      </p>
    );
  }
  if (fact.kind === 'failed') {
    return (
      <p style={warnStyle} role="note">
        {label}: {kindWords(fact.reason ?? 'unknown')} — the facts are unavailable.
      </p>
    );
  }
  const rows = rowWords();
  if (rows.length === 0) {
    return (
      <p style={noteStyle} role="note">
        {emptyWords}
      </p>
    );
  }
  const seenCounts = new Map<string, number>();
  return (
    <ul style={{ display: 'grid', gap: 2, margin: 0, padding: 0, listStyle: 'none' }}>
      {rows.map((line) => {
        // Content-derived keys, unique even when two claims word the same remedy:
        // the first occurrence keeps the bare line, the Nth gets an `#N` suffix —
        // stable across re-renders, never the array index.
        const text = String(line);
        const seen = seenCounts.get(text) ?? 0;
        seenCounts.set(text, seen + 1);
        const key = seen === 0 ? text : `${text}#${seen}`;
        return (
          <li key={key} style={noteStyle}>
            {line}
          </li>
        );
      })}
    </ul>
  );
}

/** The selected workload's resources block (WI-1160), on the ordinary status screen:
 *  Services, the application's own ResourceClaims, and the CR's secret bindings, in
 *  the CLI's message order. Each block independently says which of the three answers
 *  it carries; a refusal of one never blanks the others, and a denied or missing CR
 *  never reads as "no secret bindings". The claims' under-row remedies — the not-Ready
 *  why, the firing advisories, the ACTIVE reconcile timeout — are the operator's
 *  actionable lines, the CLI's words, aged against the page's clock. */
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
  return (
    <div style={{ display: 'grid', gap: 6 }}>
      <FactBlock
        label="Services"
        fact={services}
        emptyWords={`No services for this workload in ${ns} — the application's spec.expose may be omitted, so the operator renders none.`}
        unavailableWords="The read carried no services fact for this workload, so its Services are unavailable."
        rowWords={() =>
          services?.kind === 'listed'
            ? services.services.map((s) => serviceWords(s.name, s.type, s.clusterIp, s.ports))
            : []
        }
      />
      <FactBlock
        label="Resource claims"
        fact={claims}
        emptyWords="No resource claims — the application declares no needs.* resources."
        unavailableWords="The read carried no claims fact for this workload, so its resource claims are unavailable."
        rowWords={() => {
          if (claims?.kind !== 'listed') return [];
          const rows: ReactNode[] = [];
          for (const c of claims.claims) {
            rows.push(claimWords(c));
            rows.push(...claimRemedyLines(c, now));
          }
          return rows;
        }}
      />
      <FactBlock
        label="Secret bindings"
        fact={
          // The bindings are only asked of a CR that was read; a missing or refused CR
          // (or an old answer without the field) is unavailable — NEVER "none".
          secretRefs === undefined || secretRefs === null ? undefined : { kind: 'listed' as const }
        }
        emptyWords="The application declares no secret bindings."
        unavailableWords="The CR's secret bindings are unavailable — the CR was missing or its read was refused, or the answer predates this fact."
        rowWords={() => (secretRefs ?? []).map(secretRefWords)}
      />
    </div>
  );
}
