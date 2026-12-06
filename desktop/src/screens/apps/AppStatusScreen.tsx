// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// One registration's own status page (WI-1058): the drill-in an Applications row opens —
// the exact read `app status` answers for this name and this workload pick. The facts are
// the typed answer's own, worded with the list's projection: the registration row, the
// logical application label, the requested Git revision beside the synced revision (kept
// apart, WI-1120 — neither proves the other), the sibling registrations of the same
// application as the scoped sibling list answered, the bundle's workloads, and — for the
// workload the read carried — the exact inner CR's phase, its measured image-pin (pinned,
// honestly not pinned, or unavailable; WI-1120) with the tracked tag and resolved digest
// when reported, and the pods in the kubelet's own words (name, readiness out of its own
// denominator, the waiting reason, the restart count).
//
// The registration's own Argo CD diagnostics (WI-1157) render beside those facts: the
// AppProject and source directory, the registration's OWN health verdict beside the
// child-health roll-up (two facts that can disagree, neither stands in for the other),
// the conditions with every message's line structure kept (bounded and login-redacted
// before the wire; a cut says so), the last three deployments newest-first, and the
// tracked `status.resources[]` rows. Absent and measured-empty are two different facts
// in all of them, and an answer predating a fact says so — nothing is invented.
//
// The read gates everything, as the list page does (B78): pending, rejected, the whole
// ClusterReach, a reached `missing` (a no-match answer — never an error, never another
// registration), a reached read with no report. Partial child facts stay partial: a refused
// sibling scope, CR read or pod read is said in its own place and never costs the facts
// beside it; a zero-pod list is its own honest zero; and every why (pick a workload,
// unknown pick, unsynced bundle, unknown namespace, wrong identity) is the typed answer's
// own and is worded as such — nothing is dressed up as data and no child read is claimed
// where none ran. Back and the workload picker are real controls the host wires: the picker
// asks the wire again with that exact pick (a new identity), it claims nothing itself.
// No query, no effect, no transport, no clock of its own; the optional `liveControl` is a
// header slot the host injects, and the optional `logs`, `open`, `remove`, `restart`,
// `rollback` and `unpin` wirings are the host's sections — Remove (WI-1098) renders its
// choices-before-review, Restart (WI-1107) its explicit workload/bundle asks, Rollback
// (WI-1113) its revision-or-digest ask, and Unpin (WI-1122) its one-workload pin-review
// ask, only on this Found body, from the read's own facts.
import type { ReactNode } from 'react';
import { Button } from '../../components/Button';
import { type DataColumn, DataTable, type SortState } from '../../components/DataTable';
import { SpinnerGapIcon } from '../../components/icons';
import { PageHeader } from '../../components/PageHeader';
import { StatePanel } from '../../components/StatePanel';
import { StatusPill } from '../../components/StatusPill';
import type { Tone } from '../../components/tone';
import type { AppListRow } from '../../ipc/generated/AppListRow';
import type { CrFacts } from '../../ipc/generated/CrFacts';
import type { LiveRead } from '../../ipc/generated/LiveRead';
import type { NamedRegistration } from '../../ipc/generated/NamedRegistration';
import type { NoPodRead } from '../../ipc/generated/NoPodRead';
import type { PodFact } from '../../ipc/generated/PodFact';
import type { PodFacts } from '../../ipc/generated/PodFacts';
import type { RegistrationConditions } from '../../ipc/generated/RegistrationConditions';
import type { RegistrationHistoryEntry } from '../../ipc/generated/RegistrationHistoryEntry';
import type { RegistrationStatus } from '../../ipc/generated/RegistrationStatus';
import type { SiblingFacts } from '../../ipc/generated/SiblingFacts';
import type { TrackedResourceRow } from '../../ipc/generated/TrackedResourceRow';
import type { UiError } from '../../ipc/generated/UiError';
import type { WorkloadDetail } from '../../ipc/generated/WorkloadDetail';
import type { WorkloadRef } from '../../ipc/generated/WorkloadRef';
import { type AccessActions, AccessState, ReadErrorState } from '../access/AccessState';
import type { AppLogsPanelWiring } from './AppLogsPanel';
import { AppLogsPanel } from './AppLogsPanel';
import type { AppOpenPanelWiring } from './AppOpenPanel';
import { AppOpenPanel } from './AppOpenPanel';
import { envCell, healthTone, healthWords, UNMEASURED } from './AppsScreen';
import { AppRemoveSection, type AppRemoveWiring } from './remove/AppRemove';
import { AppRestartSection, type AppRestartWiring } from './restart/AppRestart';
import { AppRollbackSection, type AppRollbackWiring } from './rollback/AppRollback';
import { kubeWords } from './status/kubeWords';
import {
  formatPodAge,
  freshnessWords,
  podAgeCell,
  StaleConfigNote,
  WorkloadDiagnostics,
} from './status/WorkloadDiagnostics';
import { WorkloadOverview } from './status/WorkloadOverview';
import { WorkloadResources } from './status/WorkloadResources';
import { AppUnpinSection, type AppUnpinWiring } from './unpin/AppUnpin';

export { kubeWords } from './status/kubeWords';

export interface AppStatusScreenProps {
  /** The read target's name, for the access panels' titles. */
  readonly target: string;
  /** The registration this page names — the read's identity, part one. */
  readonly registration: string;
  /** The workload pick this page asked with — `null` is the registration alone. */
  readonly workload: string | null;
  /** The last contact that succeeded before this read: `null` is never shown as 0. */
  readonly lastContact: number | null;
  /** The clock this page ages instants against — the host's, never an ambient one. */
  readonly now: number;
  readonly actions: AccessActions;
  /**
   * The one app status read, already made: the page's primary gate. Local presentation
   * state only — not a new IPC envelope or contract.
   */
  readonly read:
    | { readonly status: 'pending' }
    | { readonly status: 'error'; readonly error: UiError }
    | { readonly status: 'ready'; readonly value: LiveRead<NamedRegistration> };
  /** The read is in flight right now — its poll or a manual refresh. */
  readonly fetching: boolean;
  /** The read's polling gate (the tab, the Live switch, the window, the saved pause). */
  readonly polling: boolean;
  /**
   * When this page last had a REACHED read, as that read's own `at`; a later failure
   * retains it, and `null` is never shown as 0 or "just now".
   */
  readonly lastReadAt: number | null;
  /** The manual Refresh can actually start a read now (gates open, owner alive, unblocked). */
  readonly refreshOpen: boolean;
  /** Back to the Applications list — the host's own visible control, wired here. */
  readonly onBack: () => void;
  /** Ask the wire again with this exact workload pick (a new identity, a new read). */
  readonly onChooseWorkload: (name: string) => void;
  /**
   * Open one exact registration on this page — the sibling rows' per-row ask (WI-1161):
   * a new read identity, the SAME target and scope the current page reads with.
   */
  readonly onOpenRegistration: (registration: string) => void;
  /** A header action slot the host injects; absent, it invents no Live state. */
  readonly liveControl?: ReactNode;
  /**
   * The Logs section's wiring, the host owns (WI-1063); the section renders only where a
   * registration was found — usable — and per-pod asks ride the pods the read listed.
   * Absent (a screen rendered without it), no Logs section exists at all.
   */
  readonly logs?: AppLogsPanelWiring;
  /**
   * The Open section's wiring, the host owns (WI-1068); the section renders only where a
   * registration was found — `app open` is usable for exactly the shown selection. Absent
   * (a screen rendered without it), no Open section exists at all.
   */
  readonly open?: AppOpenPanelWiring;
  /**
   * The Remove section's wiring, the host owns (WI-1098): the one real review callback the
   * owning route supplies once the native review port lands. The section renders only on the
   * Found body — a reached read of a found, named registration — and its ask is exactly the
   * choices the dialog took. Absent (a screen rendered without it), no Remove section exists
   * at all: no dead action is advertised.
   */
  readonly remove?: AppRemoveWiring;
  /**
   * The Restart section's wiring, the host owns (WI-1107): the one real review callback the
   * owning route supplies once the native restart port lands. The section renders only on
   * the Found body, and only where the read's own facts report usable workloads and still
   * carry the pick (a stale pick is never widened to the whole bundle). Absent (a screen
   * rendered without it), no Restart section exists at all: no dead action is advertised.
   */
  readonly restart?: AppRestartWiring;
  /**
   * The Rollback section's wiring, the host owns (WI-1113): the one real review callback the
   * owning route supplies once the native rollback port lands. The section renders only on
   * the Found body — a reached read of a found, named registration — and never where the
   * page's workload pick has gone stale (a stale child selection is never widened to the
   * whole registration). Absent (a screen rendered without it), no Rollback section exists
   * at all: no dead action is advertised.
   */
  readonly rollback?: AppRollbackWiring;
  /**
   * The Unpin section's wiring, the host owns (WI-1122): the one real prepare callback the
   * owning route supplies once the native unpin prepare port lands. The section renders
   * only on the Found body, and offers exactly one workload's ask — the page's pick while
   * the read's bundle still carries that name exactly once, else a sole placed workload by
   * name; a stale or duplicated pick hides it entirely (never a neighbour, never all). A
   * measured no-pin offers no ask at all. Absent (a screen rendered without it), no Unpin
   * section exists at all: no dead action is advertised.
   */
  readonly unpin?: AppUnpinWiring;
  /**
   * The page is in the explicit read-only state (WI-1158): the registration's own
   * answer says it sits outside the default visibility every existing write and stream
   * operation verifies (an unmanaged or wrong-AppProject row the wider list scope
   * surfaced). No write or stream section is advertised, and the page says so — the
   * truthful state, never a dead control. The read itself (the facts, the workload
   * drill-in, the siblings) is unaffected.
   */
  readonly readOnly?: boolean;
}

/** A pod's readiness cell: the ready count out of the kubelet's own denominator; an absent
 *  denominator is unknown (`?`), never a made-up 1. */
const readyCell = (pod: PodFact): string => `${pod.ready}/${pod.containers ?? '?'}`;

/** No column sorts (the pods stay in the cluster list order): the sort props are inert. */
const NO_SORT: SortState = { column: 'name', direction: 'ascending' };
const keepSort = (): void => undefined;

/** The pods table's columns: the kubelet's own facts, WI-1159's own-fact age and env-config
 *  freshness (each pod's start stamp aged by the page's clock; the composed read's
 *  three-way staleness answer, unknown said as such), plus the per-pod Logs ask (WI-1063)
 *  when the section's wiring is there — each row's ask names that exact pod. */
const podColumns = (
  now: number,
  onPodAsk: ((pod: string) => void) | undefined,
): readonly DataColumn<PodFact>[] => {
  const base: readonly DataColumn<PodFact>[] = [
    { id: 'name', header: 'Name', cell: (pod) => pod.name ?? '?' },
    { id: 'ready', header: 'Ready', cell: (pod) => readyCell(pod) },
    { id: 'phase', header: 'Phase', cell: (pod) => pod.phase ?? UNMEASURED },
    { id: 'waiting', header: 'Waiting', cell: (pod) => pod.waiting ?? UNMEASURED },
    { id: 'restarts', header: 'Restarts', align: 'end', cell: (pod) => String(pod.restarts) },
    { id: 'age', header: 'Age', cell: (pod) => podAgeCell(pod, now) },
    {
      id: 'config',
      header: 'Config',
      cell: (pod) =>
        pod.configFreshness === 'old' ? (
          <span style={{ color: 'var(--fg-warn, #b58900)' }}>{freshnessWords(pod)}</span>
        ) : (
          freshnessWords(pod)
        ),
    },
  ];
  return onPodAsk === undefined
    ? base
    : [
        ...base,
        {
          id: 'logs',
          header: 'Logs',
          cell: (pod) =>
            pod.name === null ? (
              <span style={{ color: 'var(--fg-faint)', fontSize: 12 }}>?</span>
            ) : (
              <Button variant="ghost" onClick={() => onPodAsk(pod.name ?? '')}>
                {`Logs ${pod.name}`}
              </Button>
            ),
        },
      ];
};

interface FactRow {
  readonly fact: string;
  readonly value: string;
  readonly tone?: Tone;
}

const FACT_COLUMNS: readonly DataColumn<FactRow>[] = [
  { id: 'fact', header: 'Fact', headerHidden: true, cell: (row) => row.fact },
  {
    id: 'value',
    header: 'Value',
    headerHidden: true,
    cell: (row) =>
      row.tone === undefined ? (
        row.value
      ) : (
        <StatusPill tone={row.tone} dot size={20}>
          {row.value}
        </StatusPill>
      ),
  },
];

/** The sibling table's columns, as the section's opener makes them (WI-1161): each named
 *  row's registration cell is the exact ask that opens THAT registration on this page
 *  (a new read identity, the same target and scope); a nameless row stays `?`. Namespace
 *  and Sync are the row's own facts; HEALTH is the sibling's OWN Argo verdict
 *  (`status.health.status`) — never the child roll-up, which can disagree and must not
 *  be presented as the registration's verdict. Absent is the unmeasured marker. */
const siblingColumns = (
  onOpen: (registration: string) => void,
): readonly DataColumn<AppListRow>[] => [
  {
    id: 'name',
    header: 'Registration',
    cell: (row) => {
      // Named rows are individually reachable: the exact ask that opens THIS
      // registration (a new read identity, the same target and scope). A nameless
      // row has no address and stays `?`.
      const name = row.name;
      return name === null ? (
        <span style={{ color: 'var(--fg-faint)', fontSize: 12 }}>?</span>
      ) : (
        <Button variant="ghost" onClick={() => onOpen(name)}>
          {name}
        </Button>
      );
    },
  },
  { id: 'env', header: 'Environment', cell: (row) => envCell(row) },
  {
    id: 'namespace',
    header: 'Namespace',
    cell: (row) => row.destinationNamespace ?? UNMEASURED,
  },
  { id: 'sync', header: 'Sync', cell: (row) => row.sync ?? 'Unknown' },
  {
    id: 'health',
    header: 'Health',
    cell: (row) =>
      row.argoHealth === undefined ? (
        UNMEASURED
      ) : (
        <StatusPill tone={healthWordTone(row.argoHealth)} dot size={20}>
          {row.argoHealth}
        </StatusPill>
      ),
  },
];

/** The health WORD's one tone — the same mapping the list's `healthTone` draws from the
 *  typed verdict, applied to the registration's own `status.health.status` word. A word
 *  this build does not chart is neutral, never guessed. */
function healthWordTone(word: string): Tone {
  if (word === 'Healthy') return 'ok';
  if (word === 'Degraded' || word === 'Missing') return 'err';
  if (word === 'Progressing' || word === 'Suspended') return 'warn';
  return 'neutral';
}

/** The typed `missing` answer: a reached no-match — said as such, nothing invented. */
function Missing({ registration }: { registration: string }): ReactNode {
  return (
    <StatePanel
      tone="neutral"
      title={`Nothing answers for “${registration}”`}
      text="The cluster was reached and the exact read found no visible registration by this name: it may have been removed or renamed, or it is not a registration this window may see. Nothing is inferred here, and no other registration is shown."
    />
  );
}

/** The scoped sibling list's three answers, each in its own words — never folded into the
 *  primary's facts and never into each other. A listed row is individually reachable: its
 *  registration cell is the exact ask that opens it (WI-1161), and its per-environment
 *  facts — environment, destination namespace, sync, its OWN Argo health — are the cells
 *  the CLI's per-env summary prints. */
function Siblings({
  siblings,
  onOpenRegistration,
}: {
  siblings: SiblingFacts;
  onOpenRegistration: (registration: string) => void;
}): ReactNode {
  if (siblings.siblings === 'unlabelled') {
    return (
      <p style={{ margin: 0, color: 'var(--fg-faint)', fontSize: 12 }} role="note">
        This registration carries no application label, so it has no sibling scope: nothing else was
        asked, and nothing is implied.
      </p>
    );
  }
  if (siblings.siblings === 'unavailable') {
    return (
      <p style={{ margin: 0, color: 'var(--fg-faint)', fontSize: 12 }} role="note">
        The other registrations of this application could not be read — {kubeWords(siblings.reason)}
        . The facts above stay as they were read.
      </p>
    );
  }
  const rows = siblings.rows;
  if (rows.length === 0) {
    return (
      <p style={{ margin: 0, color: 'var(--fg-faint)', fontSize: 12 }} role="note">
        The sibling scope was read: this application has no other registrations in it.
      </p>
    );
  }
  return (
    <>
      <p style={{ margin: 0, color: 'var(--fg-faint)', fontSize: 12 }}>
        This application's other registrations, as the scope answered. Health is each registration's
        OWN Argo verdict — not the workload roll-up, which is a different fact and can disagree.
        Each name opens that exact registration.
      </p>
      <DataTable
        label="Sibling registrations"
        columns={siblingColumns(onOpenRegistration)}
        rows={rows}
        rowKey={(row) => `${row.name ?? '?'}/${row.destinationNamespace ?? '?'}/${row.env ?? ''}`}
        sort={NO_SORT}
        onSort={keepSort}
        empty="The scope named no rows."
      />
    </>
  );
}

/** The registration's OWN Argo CD conditions (WI-1157), line structure kept: the first
 *  folded line rides the `<Type>:` line and the rest render as the block they are — the
 *  failing-workload table, an interior blank and the remedy stay lines, never a folded
 *  paragraph. The text was redacted and bounded before the wire, so a cut says so, and
 *  a login or token in a quoted clone failure reads `[redacted]` — the secret never
 *  crossed. Absent (`undefined`) is an answer that carried no conditions facts at all;
 *  a present empty set is Argo CD reporting the set and finding none. Whole conditions
 *  the set bound dropped are counted, and counted here — never silently shortened. */
function Conditions({ conditions }: { conditions: RegistrationConditions | undefined }) {
  if (conditions === undefined) {
    return (
      <p style={{ margin: 0, color: 'var(--fg-faint)', fontSize: 12 }} role="note">
        This read carried no Argo CD conditions facts, so nothing is claimed here.
      </p>
    );
  }
  if (conditions.items.length === 0) {
    return (
      <p style={{ margin: 0, color: 'var(--fg-faint)', fontSize: 12 }} role="note">
        Argo CD reported no conditions for this registration.
      </p>
    );
  }
  return (
    <div style={{ display: 'grid', gap: 10 }}>
      {conditions.items.map((cond) => (
        <div
          // A condition's identity: its own type and its own text. Two conditions with
          // byte-identical text render twice either way — React accepts the repeated
          // key, and no array index leaks into the identity.
          key={`${cond.type}/${cond.lines.join('\u0000')}/${cond.truncated ? 't' : 'w'}`}
          style={{ display: 'grid', gap: 4 }}
        >
          <p style={{ margin: 0 }} role="note">
            {`${cond.type}: ${cond.lines[0] ?? ''}`}
          </p>
          {cond.lines.length > 1 && (
            <pre
              style={{
                margin: 0,
                whiteSpace: 'pre-wrap',
                font: 'inherit',
                color: 'var(--fg-faint)',
                fontSize: 12,
              }}
            >
              {cond.lines.slice(1).join('\n')}
            </pre>
          )}
          {cond.truncated && (
            <p style={{ margin: 0, color: 'var(--fg-faint)', fontSize: 12 }} role="note">
              This condition was bounded before it crossed to the screen — the lines above are a
              prefix. The full text stays in the cluster; `app status` prints it whole.
            </p>
          )}
        </div>
      ))}
      {conditions.dropped > 0 && (
        <p style={{ margin: 0, color: 'var(--fg-faint)', fontSize: 12 }} role="note">
          {`${conditions.dropped} further condition${
            conditions.dropped === 1 ? ' was' : 's were'
          } dropped by the wire bound and ${conditions.dropped === 1 ? 'is' : 'are'} not shown here; \`app status\` prints the whole set.`}
        </p>
      )}
    </div>
  );
}

/** The last three deployments, newest first (WI-1157) — the CLI's `Recent revisions` tail
 *  as a table, each id/revision/deployed time the cluster's own words. Absent is an
 *  answer that carried no history facts; an empty array is Argo CD reporting the list and
 *  finding no deployments. */
function RecentRevisions({ history }: { history: RegistrationHistoryEntry[] | undefined }) {
  if (history === undefined) {
    return (
      <p style={{ margin: 0, color: 'var(--fg-faint)', fontSize: 12 }} role="note">
        This read carried no sync-history facts, so nothing is claimed here.
      </p>
    );
  }
  if (history.length === 0) {
    return (
      <p style={{ margin: 0, color: 'var(--fg-faint)', fontSize: 12 }} role="note">
        Argo CD reported no deployments in this registration’s sync history.
      </p>
    );
  }
  return (
    <>
      <DataTable<RegistrationHistoryEntry>
        label="Recent revisions"
        columns={[
          { id: 'id', header: 'Id', cell: (e) => (e.id === undefined ? UNMEASURED : `#${e.id}`) },
          { id: 'revision', header: 'Revision', cell: (e) => e.revision ?? UNMEASURED },
          { id: 'deployed', header: 'Deployed', cell: (e) => e.deployedAt ?? UNMEASURED },
        ]}
        rows={history}
        rowKey={(e) => `${e.id ?? '?'}/${e.revision ?? ''}/${e.deployedAt ?? ''}`}
        sort={NO_SORT}
        onSort={keepSort}
        empty="The read named no deployments."
      />
      <p style={{ margin: 0, color: 'var(--fg-faint)', fontSize: 12 }} role="note">
        Newest first, at most three. The revision is what that deployment synced — a past row is not
        a rollback offer; the Rollback section owns that ask.
      </p>
    </>
  );
}

/** The tracked `status.resources[]` rows (WI-1157) — the rows `app status --resources`
 *  prints, as the cluster listed them: the bundle's AppRafter workloads beside any raw
 *  tracked kind, each cell the cluster's own answer. Absent is an unsynced (or
 *  predating-the-fact) answer; an empty array is measured-none. An entry Argo CD has not
 *  health-checked shows the unmeasured marker, never an invented verdict. */
function TrackedResources({ resources }: { resources: TrackedResourceRow[] | undefined }) {
  if (resources === undefined) {
    return (
      <p style={{ margin: 0, color: 'var(--fg-faint)', fontSize: 12 }} role="note">
        This read carried no tracked-resource facts — Argo CD has not reported `status.resources[]`
        here.
      </p>
    );
  }
  if (resources.length === 0) {
    return (
      <p style={{ margin: 0, color: 'var(--fg-faint)', fontSize: 12 }} role="note">
        Argo CD reported no tracked resources for this registration.
      </p>
    );
  }
  return (
    <DataTable<TrackedResourceRow>
      label="Tracked resources"
      columns={[
        { id: 'kind', header: 'Kind', cell: (r) => r.kind ?? UNMEASURED },
        { id: 'name', header: 'Name', cell: (r) => r.name },
        { id: 'namespace', header: 'Namespace', cell: (r) => r.namespace ?? UNMEASURED },
        { id: 'status', header: 'Status', cell: (r) => r.status ?? UNMEASURED },
        { id: 'health', header: 'Health', cell: (r) => r.health ?? UNMEASURED },
      ]}
      rows={resources}
      rowKey={(r) => `${r.kind ?? '?'}/${r.name}/${r.namespace ?? ''}`}
      sort={NO_SORT}
      onSort={keepSort}
      empty="The read named no tracked resources."
    />
  );
}

/** The bundle's workloads, each with its own ask — the pick that changes the read's
 *  identity. The picked workload's ask is done: its button says so and does nothing. */
function Workloads({
  workloads,
  picked,
  onChooseWorkload,
}: {
  workloads: readonly WorkloadRef[];
  picked: string | null;
  onChooseWorkload: (name: string) => void;
}): ReactNode {
  if (workloads.length === 0) {
    return (
      <p style={{ margin: 0, color: 'var(--fg-faint)', fontSize: 12 }} role="note">
        No AppRafter workloads were reported for this registration, so there is nothing to pick: no
        CR was read and no pods were asked for.
      </p>
    );
  }
  return (
    <ul style={{ margin: 0, paddingLeft: 0, listStyle: 'none', display: 'grid', gap: 6 }}>
      {workloads.map((ref) => {
        const chosen = picked === ref.name;
        return (
          <li
            key={`${ref.namespace ?? '?'}/${ref.name}`}
            style={{ display: 'flex', gap: 8, alignItems: 'center' }}
          >
            <Button variant="ghost" disabled={chosen} onClick={() => onChooseWorkload(ref.name)}>
              {chosen ? `Selected: ${ref.name}` : `Read ${ref.name}`}
            </Button>
            <span style={{ color: 'var(--fg-faint)', fontSize: 12 }}>
              namespace {ref.namespace ?? 'unknown'}
            </span>
          </li>
        );
      })}
    </ul>
  );
}

/** Why no child read ran — the typed answer's own why, worded. None of these is an error of
 *  the read; the registration's facts stand, and the pick itself lives in the bundle list
 *  above (where every ask is a real button). */
function NoChildRead({ why }: { why: NoPodRead }): ReactNode {
  switch (why.why) {
    case 'not_synced':
      return (
        <StatePanel
          tone="neutral"
          title="No workload to read yet"
          text="No AppRafter workloads were reported for this registration, so there was no CR to read and no pods were asked for. This is not read as a sync verdict: a synced registration can also carry only other kinds."
        />
      );
    case 'choose_workload':
      return (
        <StatePanel
          tone="neutral"
          title="Choose a workload"
          text={`This registration deploys ${why.available.length} workloads. Choose a workload above to see its CR phase and its pods.`}
        />
      );
    case 'unknown_workload':
      return (
        <StatePanel
          tone="err"
          title="The picked workload is not this registration’s"
          text={`No workload named “${why.asked}” is among this registration’s workloads (it deploys: ${why.available.join(', ')}). Nothing is shown for it, and no pods were read.`}
        />
      );
    case 'namespace_unknown': {
      return (
        <StatePanel
          tone="warn"
          title={`Workload “${why.name}” has no resolvable namespace`}
          text="No pod read was issued: with no namespace there is nothing to read in, and none was guessed."
        />
      );
    }
    case 'invalid_identity':
      return (
        <StatePanel
          tone="err"
          title="The cluster answered a different identity"
          text={`The exact read answered a workload outside this registration's reported workloads (name “${why.name}”, namespace ${why.namespace ?? 'unknown'}). That is what was answered, not a proof of what is defined: nothing is shown for it, and no pods were read.`}
        />
      );
    default: {
      const rest: never = why;
      return rest;
    }
  }
}

/** The CR's own answers, side by side with the pods' — one failing never costs the
 *  other its facts. On a read CR (WI-1120) the pin annotation and the observed image
 *  facts are said in their own measured words: a pin is the annotation's reference, a
 *  whole CR without one is honestly not pinned, and everything else — an old answer, a
 *  malformed annotation, an unreported tag — stays unavailable, never dressed up as
 *  "not pinned" or as a digest that was never read. WI-1159 ages the image resolution
 *  stamp by the page's clock when the CR reports one and it parses; an unparseable
 *  stamp drops the age, never the resolution itself. */
function Cr({ cr, now }: { cr: CrFacts; now: number }): ReactNode {
  if (cr.cr === 'found') {
    let pin: ReactNode;
    if (cr.pin === undefined) {
      pin = 'The read carried no pin facts, so the pin state is unavailable.';
    } else {
      switch (cr.pin.pin) {
        case 'pinned':
          pin = `The workload CR is pinned to ${cr.pin.reference} (its image-pin annotation).`;
          break;
        case 'not_pinned':
          pin =
            'The workload CR was read whole and carries no image-pin annotation: it is not pinned.';
          break;
        case 'malformed':
          pin =
            'The CR’s image-pin annotation is not a readable image reference, so the pin state is unavailable.';
          break;
        default: {
          const rest: never = cr.pin;
          pin = rest;
        }
      }
    }
    const tag = cr.image?.tag;
    const resolved = cr.image?.resolved;
    const resolvedAt = cr.image?.resolvedAt;
    const resolvedAge =
      resolvedAt != null && !Number.isNaN(Date.parse(resolvedAt))
        ? ` (resolved ${formatPodAge(resolvedAt, now)} ago)`
        : '';
    return (
      <div style={{ display: 'grid', gap: 6 }}>
        <p style={{ margin: 0 }} role="note">
          {cr.phase === null
            ? 'The inner Application CR was read; its status.phase is not written yet.'
            : `The inner Application CR’s phase: ${cr.phase}.`}
        </p>
        <p style={{ margin: 0 }} role="note">
          {pin}
        </p>
        {(tag !== undefined || resolved !== undefined) && (
          <p style={{ margin: 0 }} role="note">
            {tag !== undefined && resolved !== undefined
              ? `The CR tracks ${tag}, resolved to ${resolved}${resolvedAge}.`
              : tag !== undefined
                ? `The CR tracks ${tag}; no resolved digest is reported.`
                : `The CR’s resolved image: ${resolved}${resolvedAge}; no tracked tag is reported.`}
          </p>
        )}
      </div>
    );
  }
  if (cr.cr === 'missing') {
    return (
      <p style={{ margin: 0, color: 'var(--fg-faint)', fontSize: 12 }} role="note">
        The exact inner Application CR was not found where this workload resolves — it may be
        unsynced or removed. The pods’ own facts below, if any, are independent of it.
      </p>
    );
  }
  return (
    <p style={{ margin: 0, color: 'var(--fg-faint)', fontSize: 12 }} role="note">
      The CR read was refused — {kubeWords(cr.reason)}. The pods’ own facts below, if any, are
      independent of it.
    </p>
  );
}

/** The pod read's own answers: a listed zero is a fact, a refusal is said, never invented.
 *  With the Logs section wired, each pod row carries its own exact ask (WI-1063). The
 *  age and freshness columns are the page's clock and the composed read's answer (WI-1159);
 *  the rotation note rides only when at least one pod IS old. */
function Pods({
  pods,
  now,
  onPodAsk,
}: {
  pods: PodFacts;
  now: number;
  onPodAsk: ((pod: string) => void) | undefined;
}): ReactNode {
  if (pods.kind === 'failed') {
    return (
      <p style={{ margin: 0, color: 'var(--fg-faint)', fontSize: 12 }} role="note">
        The pod read was refused — {kubeWords(pods.reason)}. The CR’s facts above stand.
      </p>
    );
  }
  return (
    <div style={{ display: 'grid', gap: 6 }}>
      <DataTable<PodFact>
        label="Pods"
        columns={podColumns(now, onPodAsk)}
        rows={pods.pods}
        rowKey={(pod) => `${pod.name ?? '?'}/${pod.phase ?? ''}/${pod.waiting ?? ''}`}
        sort={NO_SORT}
        onSort={keepSort}
        empty="The read succeeded and listed no pods: the workload’s selector matched none."
      />
      <StaleConfigNote pods={pods.pods} />
    </div>
  );
}

/** The carried workload's facts: which workload, its CR (its diagnostics beside the
 *  pin and image facts, WI-1159), its pods — and the honest word where the bundle's
 *  only reported workload was read without an explicit pick. */
function WorkloadRead({
  detail,
  picked,
  bundleSize,
  now,
  onPodAsk,
}: {
  detail: WorkloadDetail;
  picked: string | null;
  bundleSize: number;
  now: number;
  onPodAsk: ((pod: string) => void) | undefined;
}): ReactNode {
  const suffix =
    picked === null
      ? bundleSize === 1
        ? ' — the bundle’s only reported workload, read without an explicit pick'
        : ' — read without an explicit pick'
      : '';
  return (
    <section style={{ display: 'grid', gap: 10 }}>
      <h2 style={{ margin: 0, fontSize: 16 }}>
        Workload {detail.workload.name}
        {suffix}
      </h2>
      <p style={{ margin: 0, color: 'var(--fg-faint)', fontSize: 12 }}>
        namespace {detail.workload.namespace ?? 'unknown'}
      </p>
      <Cr cr={detail.cr} now={now} />
      {detail.cr.cr === 'found' && (
        <WorkloadDiagnostics diagnostics={detail.cr.diagnostics} now={now} />
      )}
      <Pods pods={detail.pods} now={now} onPodAsk={onPodAsk} />
      <WorkloadResources detail={detail} now={now} />
    </section>
  );
}

/** The typed `selected` arm: what the read carried, or its typed why, or the honest
 *  nothing of a read that was not asked to descend. */
function Selected({
  selected,
  picked,
  bundleSize,
  now,
  onPodAsk,
}: {
  selected: RegistrationStatus['selected'];
  picked: string | null;
  bundleSize: number;
  now: number;
  onPodAsk: ((pod: string) => void) | undefined;
}): ReactNode {
  switch (selected.selected) {
    case 'not_requested':
      // The read was not asked to drill in: it claims nothing here.
      return null;
    case 'not_asked':
      return <NoChildRead why={selected.why} />;
    case 'read':
      return (
        <WorkloadRead
          detail={selected.detail}
          picked={picked}
          bundleSize={bundleSize}
          now={now}
          onPodAsk={onPodAsk}
        />
      );
    default: {
      const rest: never = selected;
      return rest;
    }
  }
}

/** Where a workload roll-up could exist and does not: the registration tracks no
 *  AppRafter workload (or has not synced once), so there is no child verdict to fold —
 *  said as the structural fact it is, never as an invented health word. */
const NO_ROLLUP_WORDS = 'none — no tracked workload roll-up';

/** The registration's whole typed answer: its facts, its siblings, its workloads, and the
 *  carried child read — each partial fact in its own place. The Logs section renders here
 *  alone: the registration was found, so `app logs` is usable (WI-1063). */
function Found({
  answer,
  picked,
  now,
  onChooseWorkload,
  onOpenRegistration,
  logs,
  open,
  remove,
  restart,
  rollback,
  unpin,
}: {
  answer: RegistrationStatus;
  picked: string | null;
  now: number;
  onChooseWorkload: (name: string) => void;
  onOpenRegistration: (registration: string) => void;
  logs: AppLogsPanelWiring | undefined;
  open: AppOpenPanelWiring | undefined;
  remove: AppRemoveWiring | undefined;
  restart: AppRestartWiring | undefined;
  rollback: AppRollbackWiring | undefined;
  unpin: AppUnpinWiring | undefined;
}): ReactNode {
  const { row, application, workloads, siblings, selected } = answer;
  // The registration's OWN Argo CD verdict, with honest fallbacks only, in order: the
  // answer's own fact (WI-1157); then the ROW's own verdict (WI-1161 — the same listed
  // fact, where an answer carried the row but predates the status field); then — and
  // only for an answer predating BOTH — a Health::Registration row, where the old fold
  // DID fall back to `status.health.status`, so that arm's value is the own verdict BY
  // CONSTRUCTION and is safely distinguishable from a roll-up (a Bundle arm is never
  // used: the children's fold is not the registration's verdict, and a mid-rollout
  // bundle can disagree with its parent).
  const argoHealth =
    answer.argoHealth ??
    row.argoHealth ??
    (row.health.source === 'registration' ? (row.health.status ?? null) : null);
  const podNames =
    selected.selected === 'read' && selected.detail.pods.kind === 'listed'
      ? selected.detail.pods.pods
          .map((pod) => pod.name)
          .filter((name): name is string => name !== null)
      : [];
  const facts: FactRow[] = [
    { fact: 'Registration', value: row.name ?? '?' },
    { fact: 'Environment', value: envCell(row) },
    { fact: 'Namespace', value: row.destinationNamespace ?? '?' },
    // WI-1157: the AppProject the exact read enforced and the source directory Argo CD
    // renders from — both from the same GET, both absent-able (an old answer or an
    // unwritten spec field is the unmeasured marker, never a made-up default).
    { fact: 'Project', value: answer.project ?? UNMEASURED },
    { fact: 'Source path', value: answer.sourcePath ?? UNMEASURED },
    { fact: 'Workloads', value: row.workloads === null ? UNMEASURED : String(row.workloads) },
    { fact: 'Repo', value: row.repo ?? UNMEASURED },
    { fact: 'Sync', value: row.sync ?? 'Unknown' },
    // WI-1120: the two revisions the readback keeps apart — what the registration
    // requests, and what Argo CD last synced. Absent is UNMEASURED, never the other
    // field, and neither row reads as a deployment verdict.
    { fact: 'Requested Git revision', value: answer.targetRevision ?? UNMEASURED },
    { fact: 'Synced revision', value: answer.syncRevision ?? UNMEASURED },
    {
      // WI-1157: the registration's OWN Argo CD verdict (`status.health.status`), held
      // beside the workload fold below. An answer predating the fact, or a registration
      // Argo CD has not health-checked, shows UNMEASURED — except on a Health::Registration
      // row, where the old single fact IS the registration's own verdict by construction
      // (the fold fell back to it), so it stays visible rather than going dark.
      fact: 'Argo CD health',
      value: argoHealth ?? UNMEASURED,
      ...(argoHealth !== null && { tone: healthWordTone(argoHealth) }),
    },
    {
      // WI-1157: the child-health roll-up, named as its own row. Where the bundle fold
      // answered, its words are the list's own projection; where no fold exists (no
      // tracked AppRafter workload), that structural fact is said — never folded into
      // the Argo CD row above.
      fact: 'Workload health',
      value: row.health.source === 'bundle' ? healthWords(row.health) : NO_ROLLUP_WORDS,
      ...(row.health.source === 'bundle' && { tone: healthTone(row.health) }),
    },
    {
      fact: 'Application label',
      value: application ?? 'none — a legacy registration (no application label)',
    },
  ];
  return (
    <div style={{ display: 'grid', gap: 18 }}>
      <DataTable<FactRow>
        label={`Registration facts of ${row.name ?? 'the registration'}`}
        columns={FACT_COLUMNS}
        rows={facts}
        rowKey={(entry) => entry.fact}
        sort={NO_SORT}
        onSort={keepSort}
        empty="The read named no facts."
      />
      <p style={{ margin: 0, color: 'var(--fg-faint)', fontSize: 12 }} role="note">
        The requested Git revision is what this registration asks for; the synced revision is what
        Argo CD last applied. Neither proves the other.
      </p>
      {/* WI-1157: the registration's own Argo CD diagnostics, each in its own section —
          conditions keep their line structure (the remedy is lines, not a paragraph), the
          history is the newest three, and the tracked resources are the rows `--resources`
          prints. Absent and measured-empty stay two different facts in all three. */}
      <section style={{ display: 'grid', gap: 8 }}>
        <h2 style={{ margin: 0, fontSize: 16 }}>Argo CD conditions</h2>
        <Conditions conditions={answer.conditions} />
      </section>
      <section style={{ display: 'grid', gap: 8 }}>
        <h2 style={{ margin: 0, fontSize: 16 }}>Recent revisions</h2>
        <RecentRevisions history={answer.history} />
      </section>
      <section style={{ display: 'grid', gap: 8 }}>
        <h2 style={{ margin: 0, fontSize: 16 }}>Tracked resources</h2>
        <TrackedResources resources={answer.resources} />
      </section>
      <section style={{ display: 'grid', gap: 8 }}>
        <h2 style={{ margin: 0, fontSize: 16 }}>Workloads of this registration</h2>
        <Workloads workloads={workloads} picked={picked} onChooseWorkload={onChooseWorkload} />
      </section>
      {/* WI-1161: the bundle overview — the whole-bundle table `app status` prints, from
          the read's own two namespace-scoped bulk reads (a whole-bundle ask only). Each
          row's name is the exact drill-in ask; the picked workload's row says so. */}
      <section style={{ display: 'grid', gap: 8 }}>
        <h2 style={{ margin: 0, fontSize: 16 }}>Workload overview</h2>
        <WorkloadOverview
          bundle={answer.bundle}
          picked={picked}
          onChooseWorkload={onChooseWorkload}
        />
      </section>
      <section style={{ display: 'grid', gap: 8 }}>
        <h2 style={{ margin: 0, fontSize: 16 }}>Sibling registrations</h2>
        <Siblings siblings={siblings} onOpenRegistration={onOpenRegistration} />
      </section>
      <section style={{ display: 'grid', gap: 8 }}>
        <h2 style={{ margin: 0, fontSize: 16 }}>Workload read</h2>
        <Selected
          selected={selected}
          picked={picked}
          bundleSize={workloads.length}
          now={now}
          onPodAsk={logs === undefined ? undefined : (pod) => logs.onAsk(false, pod)}
        />
      </section>
      {logs !== undefined && (
        <section style={{ display: 'grid', gap: 8 }}>
          <h2 style={{ margin: 0, fontSize: 16 }}>Logs</h2>
          <AppLogsPanel {...logs} pods={podNames} workloadPick={picked} />
        </section>
      )}
      {open !== undefined && (
        <section style={{ display: 'grid', gap: 8 }}>
          <h2 style={{ margin: 0, fontSize: 16 }}>Open</h2>
          <AppOpenPanel {...open} />
        </section>
      )}
      {/* Restart asks exactly what the read's own facts name (WI-1107): the row's real
          metadata.name is the registration, the pick's own ask only while the read's bundle
          still carries it, and the whole-bundle ask only as its own deliberate button. */}
      {restart !== undefined && row.name !== null && (
        <AppRestartSection
          registration={row.name}
          workloads={workloads}
          picked={picked}
          wiring={restart}
        />
      )}
      {/* Rollback asks exactly what the read's own facts name (WI-1113): the row's real
          metadata.name is the registration, the bundle's reported workloads are the only
          child selections offered, and a stale pick hides the section rather than widening.
          Unlike Restart, the section stands even where no workloads are reported: an
          explicit whole-registration Git revision needs no workload inventory, and the
          dialog never claims a zero count for an inventory it does not know. */}
      {rollback !== undefined && row.name !== null && (
        <AppRollbackSection
          registration={row.name}
          workloads={workloads}
          picked={picked}
          wiring={rollback}
        />
      )}
      {/* Unpin asks for exactly one workload's read-only pin review (WI-1122): the row's
          real metadata.name is the registration, the subject is the page's own pick only
          while the read's bundle still carries that name exactly once — a stale or
          duplicated pick hides the section rather than widening — else a sole placed
          workload, offered by name. A measured no-pin offers no ask at all. */}
      {unpin !== undefined && row.name !== null && (
        <AppUnpinSection
          registration={row.name}
          workloads={workloads}
          picked={picked}
          selected={selected}
          wiring={unpin}
        />
      )}
      {/* Remove is the last section and only where the read's own facts name a registration:
          the row's real metadata.name is the exact target, and the read's own application
          label — never a hyphen split, never the workload pick — is the only group offered
          (WI-1098). */}
      {remove !== undefined && row.name !== null && (
        <AppRemoveSection
          key={`${row.name}/${application ?? ''}`}
          registration={row.name}
          application={application}
          wiring={remove}
        />
      )}
    </div>
  );
}

/** The page body, gated by the read exactly as the list's is by its read. */
function Body(props: AppStatusScreenProps): ReactNode {
  const { target, now, lastContact, actions, read, fetching, polling, refreshOpen, registration } =
    props;
  if (read.status === 'pending') {
    // Truly idle and never read, with a refresh that could start one: the shared invite,
    // not a permanent spinner. Any in-flight read keeps the reading panel.
    if (!fetching && !polling && refreshOpen) {
      return (
        <StatePanel
          tone="neutral"
          title="Not read yet"
          text="The Live switch is paused and this page has read nothing so far. Press Refresh to read it now."
        />
      );
    }
    return <StatePanel icon={SpinnerGapIcon} spin title={`Reading ${registration}…`} />;
  }
  if (read.status === 'error') {
    return (
      <ReadErrorState
        target={target}
        error={read.error}
        lastContact={lastContact}
        now={now}
        actions={actions}
      />
    );
  }
  const { value } = read;
  // The reach alone decides access (B78): a non-reached cluster shows its own state and no
  // facts, whatever the read may have carried — "could not read" is never "no registration".
  if (value.reach.status !== 'reached') {
    return (
      <AccessState
        target={target}
        reach={value.reach}
        lastContact={lastContact}
        now={now}
        actions={actions}
      />
    );
  }
  if (value.report === null) {
    // A reached read that answers no report is an honest gap, never a no-match claim.
    return (
      <StatePanel
        tone="neutral"
        title="No registration status in this read"
        text="The cluster was reached, but this read answered no report: nothing is inferred here."
      />
    );
  }
  const answer = value.report;
  if (answer.registration === 'missing') {
    return <Missing registration={registration} />;
  }
  // The read-only page declines every wiring (WI-1158): no section the operations'
  // exact checks would refuse, whatever the host passed.
  const readOnly = props.readOnly ?? false;
  return (
    <Found
      answer={answer.status}
      picked={props.workload}
      now={now}
      onChooseWorkload={props.onChooseWorkload}
      onOpenRegistration={props.onOpenRegistration}
      logs={readOnly ? undefined : props.logs}
      open={readOnly ? undefined : props.open}
      remove={readOnly ? undefined : props.remove}
      restart={readOnly ? undefined : props.restart}
      rollback={readOnly ? undefined : props.rollback}
      unpin={readOnly ? undefined : props.unpin}
    />
  );
}

/** A forward this page started while the registration was still found: wherever the body
 *  lands when a refresh stops saying Found — pending, a refused read, a denied or
 *  unreachable cluster, no report, or the typed `missing` — the owned run keeps ONE
 *  reachable Stop. The Open section and its address are gone with the Found body (nothing
 *  stale is claimed), the run is not silently kept alive without its control, and the end
 *  retires the strip (WI-1068). */
function ActiveForward({ open }: { open: AppOpenPanelWiring }): ReactNode {
  if (!open.stopOpen) return null;
  return (
    <aside
      aria-label="Application port-forward"
      style={{
        display: 'flex',
        gap: 10,
        alignItems: 'center',
        flexWrap: 'wrap',
        margin: '0 0 12px',
        padding: '10px 12px',
        borderRadius: 8,
        border: '1px solid var(--border)',
      }}
    >
      <p style={{ margin: 0, fontSize: 12 }}>
        The registration’s status is unavailable. You can still stop the port-forward requested from
        this page.
      </p>
      <Button onClick={open.onStop}>Stop the forward</Button>
    </aside>
  );
}

export function AppStatusScreen(props: AppStatusScreenProps): ReactNode {
  // The one fact that decides whether the Open section exists: the body says Found. Any
  // other body keeps the owned forward's Stop reachable, once above the body.
  const foundShown =
    props.read.status === 'ready' &&
    props.read.value.reach.status === 'reached' &&
    props.read.value.report !== null &&
    props.read.value.report.registration !== 'missing';
  // The explicit read-only state (WI-1158): the answer's own eligibility fact said this
  // registration is outside the default visibility the operations verify, so no write
  // or stream section is advertised — even if a wiring arrived, the page declines it.
  const readOnly = props.readOnly ?? false;
  const note = readOnly ? (
    <p role="note" style={{ margin: '12px 0 0', color: 'var(--fg-faint)', fontSize: 12 }}>
      Read-only: this registration is outside the default visibility the existing operations verify
      (apprafter-managed, AppProject 'apps'), so it has no Logs, Open, Remove, Restart, Rollback or
      Unpin sections here. The facts below are still this registration's own read, exactly as the
      cluster answered.
    </p>
  ) : undefined;
  return (
    <div className="page">
      {/* The visible back action is the page's own: it returns to the list on the same target. */}
      <p style={{ margin: '0 0 4px' }}>
        <Button variant="ghost" onClick={props.onBack}>
          Back to applications
        </Button>
      </p>
      <PageHeader
        title={props.registration}
        size={22}
        sub="One registration's own status — the read `app status` answers for exactly this name and workload pick."
        actions={props.liveControl}
      />
      {note}
      {!foundShown && props.open !== undefined && <ActiveForward open={props.open} />}
      <Body {...props} />
    </div>
  );
}
