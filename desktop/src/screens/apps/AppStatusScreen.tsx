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
import type { KubeErrorKind } from '../../ipc/generated/KubeErrorKind';
import type { LiveRead } from '../../ipc/generated/LiveRead';
import type { NamedRegistration } from '../../ipc/generated/NamedRegistration';
import type { NoPodRead } from '../../ipc/generated/NoPodRead';
import type { PodFact } from '../../ipc/generated/PodFact';
import type { PodFacts } from '../../ipc/generated/PodFacts';
import type { RegistrationStatus } from '../../ipc/generated/RegistrationStatus';
import type { SiblingFacts } from '../../ipc/generated/SiblingFacts';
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
import { AppUnpinSection, type AppUnpinWiring } from './unpin/AppUnpin';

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
}

/** The CLI's classified why, as one honest phrase — no reclassification, no invention. */
export function kubeWords(kind: KubeErrorKind): string {
  switch (kind) {
    case 'unreachable':
      return 'the cluster did not answer';
    case 'unauthorized':
      return 'the credentials were refused';
    case 'forbidden':
      return 'the account may not read it';
    case 'kind_not_served':
      return 'the API does not serve this kind';
    case 'object_not_found':
      return 'the object is not there';
    case 'other':
      return 'the read failed';
    default: {
      // Exhaustive over the generated union: a new kind fails to compile, never quietly
      // renders as a known one.
      const rest: never = kind;
      return rest;
    }
  }
}

/** A pod's readiness cell: the ready count out of the kubelet's own denominator; an absent
 *  denominator is unknown (`?`), never a made-up 1. */
const readyCell = (pod: PodFact): string => `${pod.ready}/${pod.containers ?? '?'}`;

const POD_COLUMNS: readonly DataColumn<PodFact>[] = [
  { id: 'name', header: 'Name', cell: (pod) => pod.name ?? '?' },
  { id: 'ready', header: 'Ready', cell: (pod) => readyCell(pod) },
  { id: 'phase', header: 'Phase', cell: (pod) => pod.phase ?? UNMEASURED },
  { id: 'waiting', header: 'Waiting', cell: (pod) => pod.waiting ?? UNMEASURED },
  { id: 'restarts', header: 'Restarts', align: 'end', cell: (pod) => String(pod.restarts) },
];

/** No column sorts (the pods stay in the cluster list order): the sort props are inert. */
const NO_SORT: SortState = { column: 'name', direction: 'ascending' };
const keepSort = (): void => undefined;

/** The pods table's columns: the kubelet's own facts, plus the per-pod Logs ask (WI-1063)
 *  when the section's wiring is there — each row's ask names that exact pod. */
const podColumns = (
  onPodAsk: ((pod: string) => void) | undefined,
): readonly DataColumn<PodFact>[] =>
  onPodAsk === undefined
    ? POD_COLUMNS
    : [
        ...POD_COLUMNS,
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

const SIBLING_COLUMNS: readonly DataColumn<AppListRow>[] = [
  { id: 'name', header: 'Registration', cell: (row) => row.name ?? '?' },
  { id: 'env', header: 'Environment', cell: (row) => envCell(row) },
];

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
 *  primary's facts and never into each other. */
function Siblings({ siblings }: { siblings: SiblingFacts }): ReactNode {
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
        This application's other registrations, as the scope answered:
      </p>
      <DataTable
        label="Sibling registrations"
        columns={SIBLING_COLUMNS}
        rows={rows}
        rowKey={(row) => `${row.name ?? '?'}/${row.destinationNamespace ?? '?'}/${row.env ?? ''}`}
        sort={NO_SORT}
        onSort={keepSort}
        empty="The scope named no rows."
      />
    </>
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
 *  "not pinned" or as a digest that was never read. */
function Cr({ cr }: { cr: CrFacts }): ReactNode {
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
              ? `The CR tracks ${tag}, resolved to ${resolved}.`
              : tag !== undefined
                ? `The CR tracks ${tag}; no resolved digest is reported.`
                : `The CR’s resolved image: ${resolved}; no tracked tag is reported.`}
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
 *  With the Logs section wired, each pod row carries its own exact ask (WI-1063). */
function Pods({
  pods,
  onPodAsk,
}: {
  pods: PodFacts;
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
    <DataTable<PodFact>
      label="Pods"
      columns={podColumns(onPodAsk)}
      rows={pods.pods}
      rowKey={(pod) => `${pod.name ?? '?'}/${pod.phase ?? ''}/${pod.waiting ?? ''}`}
      sort={NO_SORT}
      onSort={keepSort}
      empty="The read succeeded and listed no pods: the workload’s selector matched none."
    />
  );
}

/** The carried workload's facts: which workload, its CR, its pods — and the honest word
 *  where the bundle's only reported workload was read without an explicit pick. */
function WorkloadRead({
  detail,
  picked,
  bundleSize,
  onPodAsk,
}: {
  detail: WorkloadDetail;
  picked: string | null;
  bundleSize: number;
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
      <Cr cr={detail.cr} />
      <Pods pods={detail.pods} onPodAsk={onPodAsk} />
    </section>
  );
}

/** The typed `selected` arm: what the read carried, or its typed why, or the honest
 *  nothing of a read that was not asked to descend. */
function Selected({
  selected,
  picked,
  bundleSize,
  onPodAsk,
}: {
  selected: RegistrationStatus['selected'];
  picked: string | null;
  bundleSize: number;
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
          onPodAsk={onPodAsk}
        />
      );
    default: {
      const rest: never = selected;
      return rest;
    }
  }
}

/** The registration's whole typed answer: its facts, its siblings, its workloads, and the
 *  carried child read — each partial fact in its own place. The Logs section renders here
 *  alone: the registration was found, so `app logs` is usable (WI-1063). */
function Found({
  answer,
  picked,
  onChooseWorkload,
  logs,
  open,
  remove,
  restart,
  rollback,
  unpin,
}: {
  answer: RegistrationStatus;
  picked: string | null;
  onChooseWorkload: (name: string) => void;
  logs: AppLogsPanelWiring | undefined;
  open: AppOpenPanelWiring | undefined;
  remove: AppRemoveWiring | undefined;
  restart: AppRestartWiring | undefined;
  rollback: AppRollbackWiring | undefined;
  unpin: AppUnpinWiring | undefined;
}): ReactNode {
  const { row, application, workloads, siblings, selected } = answer;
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
    { fact: 'Workloads', value: row.workloads === null ? UNMEASURED : String(row.workloads) },
    { fact: 'Repo', value: row.repo ?? UNMEASURED },
    { fact: 'Sync', value: row.sync ?? 'Unknown' },
    // WI-1120: the two revisions the readback keeps apart — what the registration
    // requests, and what Argo CD last synced. Absent is UNMEASURED, never the other
    // field, and neither row reads as a deployment verdict.
    { fact: 'Requested Git revision', value: answer.targetRevision ?? UNMEASURED },
    { fact: 'Synced revision', value: answer.syncRevision ?? UNMEASURED },
    {
      fact: 'Health',
      value: healthWords(row.health),
      tone: healthTone(row.health),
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
      <section style={{ display: 'grid', gap: 8 }}>
        <h2 style={{ margin: 0, fontSize: 16 }}>Workloads of this registration</h2>
        <Workloads workloads={workloads} picked={picked} onChooseWorkload={onChooseWorkload} />
      </section>
      <section style={{ display: 'grid', gap: 8 }}>
        <h2 style={{ margin: 0, fontSize: 16 }}>Sibling registrations</h2>
        <Siblings siblings={siblings} />
      </section>
      <section style={{ display: 'grid', gap: 8 }}>
        <h2 style={{ margin: 0, fontSize: 16 }}>Workload read</h2>
        <Selected
          selected={selected}
          picked={picked}
          bundleSize={workloads.length}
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
  return (
    <Found
      answer={answer.status}
      picked={props.workload}
      onChooseWorkload={props.onChooseWorkload}
      logs={props.logs}
      open={props.open}
      remove={props.remove}
      restart={props.restart}
      rollback={props.rollback}
      unpin={props.unpin}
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
      {!foundShown && props.open !== undefined && <ActiveForward open={props.open} />}
      <Body {...props} />
    </div>
  );
}
