// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Applications page (WI-1054): one target's whole `app list` read as a table of
// REGISTRATIONS (one Argo CD Application each, ADR 0062's bundle of 1..N workloads). The
// read gates everything, as the Overview's status read does (B78): a pending read is the
// reading panel, a rejected read is the couldn't-read panel, and a non-reached cluster is
// its access state with no table under it — a partial or refused access is never dressed up
// as "no applications", and a reached empty list is its own honest zero. Every cell is the
// row's own fact in the CLI's words (the same projection `app list` renders): a null env is
// `(base)`, a null workload count is the unmeasured em-dash — never 0, which would read as
// broken for an application that is merely new — a null sync is Unknown, and the health cell
// is the bundle's fold (worst word verbatim when every workload agrees, `<worst> k/n` when
// they disagree, `· k pinned` where a rollback pin would otherwise hide behind a sibling)
// or the registration's own verdict when it tracks no AppRafter workload. HEALTH is Argo
// CD's verdict on the Application CRs, never pod state — the note under the table says so,
// as the CLI's footer does.
//
// The filters are this page's local, factual view of the rows it was given: a name
// substring, the environments the rows themselves name, and the pins the shared bundle
// fold carries. They make no call and hide nothing from the honest states above. The rows'
// ONE control is the registration-name button the host may wire (WI-1058) — a read-only
// jump to that registration's own status page, nothing else. Without it (pure tests,
// unwired hosts) the cell is plain text. The one write-shaped control is the host-wired
// "Add application" (WI-1086): it only OPENS the host's wizard — the page itself makes no
// call, and without the prop it is advertised nowhere. No query, no effect, no transport,
// no clock of its own; the optional `liveControl` is a header slot the host injects.
import { type ReactNode, useId, useState } from 'react';
import { Button } from '../../components/Button';
import { ChipSelect } from '../../components/ChipSelect';
import { type DataColumn, DataTable, type SortState } from '../../components/DataTable';
import { SpinnerGapIcon } from '../../components/icons';
import { PageHeader } from '../../components/PageHeader';
import { StatePanel } from '../../components/StatePanel';
import { StatusPill } from '../../components/StatusPill';
import { Switch } from '../../components/Switch';
import { TextField } from '../../components/TextField';
import type { Tone } from '../../components/tone';
import type { AppListHealth } from '../../ipc/generated/AppListHealth';
import type { AppListRow } from '../../ipc/generated/AppListRow';
import type { BundleHealth } from '../../ipc/generated/BundleHealth';
import type { LiveRead } from '../../ipc/generated/LiveRead';
import type { UiError } from '../../ipc/generated/UiError';
import type { AppListScope } from '../../state/apps';
import { type AccessActions, AccessState, ReadErrorState } from '../access/AccessState';

export interface AppsScreenProps {
  /** The read target's name, for the access panels' titles. */
  readonly target: string;
  /** The last contact that succeeded before this read: `null` is never shown as 0. */
  readonly lastContact: number | null;
  /** The clock this page ages instants against — the host's, never an ambient one. */
  readonly now: number;
  readonly actions: AccessActions;
  /**
   * The one app list read, already made: the page's primary gate. Local presentation state
   * only — not a new IPC envelope or contract.
   */
  readonly read:
    | { readonly status: 'pending' }
    | { readonly status: 'error'; readonly error: UiError }
    | { readonly status: 'ready'; readonly value: LiveRead<AppListRow[]> };
  /** The read is in flight right now — its poll or a manual refresh. */
  readonly fetching: boolean;
  /** The read's polling gate (the tab, the Live switch, the window, the saved pause). */
  readonly polling: boolean;
  /**
   * When this page last had a REACHED read, as that read's own `at`; a later failure
   * retains it, and `null` is never shown as 0 or "just now".
   */
  readonly lastReadAt: number | null;
  /**
   * The manual Refresh can actually start a read now (gates open, owner alive, unblocked).
   */
  readonly refreshOpen: boolean;
  /**
   * The list's READ scope (WI-1158): the AppProject allow-list, the all-projects drop
   * and the include-unmanaged drop. The controls below set it; the host owns the state
   * so the drill-in keeps the SAME scope its row was surfaced under. It selects what
   * the reads ask — it never widens a write: the operations keep their own default
   * visibility, and a row outside it answers read-only on its own page.
   */
  readonly scope: AppListScope;
  /** Ask the host for this scope: a new read identity, never a filtered table. */
  readonly onScopeChange: (scope: AppListScope) => void;
  /**
   * The row's one affordance (WI-1058): the host's open of a registration's own status page.
   * Wired, each named row's name cell is a real button carrying the registration's name;
   * a nameless row navigates nowhere and stays its honest `?`. Absent, the cell is plain
   * text — the page advertises no jump it cannot make.
   */
  readonly onOpenRegistration?: (registration: string) => void;
  /**
   * The section's Add-application entry (WI-1086), the host's wizard mount: wired, the
   * reached pages carry the one button that opens it — beside the read controls, and in
   * the honest empty's actions. Absent, no add is advertised anywhere. The button itself
   * writes nothing; the wizard's own review/confirm owns every write.
   */
  readonly onAddApplication?: () => void;
  /**
   * The section's standalone Validate entry (WI-1132), the host's panel mount: wired, the
   * header carries the one button that opens it — ABOVE the read's states, so a pending,
   * failed or unreachable cluster read never hides it; validating itself needs neither a
   * workload pick nor a reached cluster. Absent, no validate is advertised anywhere. The
   * button writes nothing; the panel's own read answers about a folder, never a cluster.
   */
  readonly onValidateManifest?: () => void;
  /**
   * The section's standalone Scaffold entry (WI-1135), the host's panel mount: wired, the
   * header carries the one button that opens it — ABOVE the read's states, beside the
   * Validate door; scaffolding answers about a folder, never a cluster, and its one write
   * waits behind the panel's own review and confirm. Absent, no scaffold is advertised
   * anywhere. It is NOT the Add registration: the wizard's entry stays its own.
   */
  readonly onScaffoldProject?: () => void;
  /** A header action slot the host injects; absent, it invents no Live state. */
  readonly liveControl?: ReactNode;
}

/** The health cell's one tone, from the verdict's own words — never a re-derivation.
 *  Exported for the drill-in (WI-1058), which words its facts with the same projection. */
export function healthTone(health: AppListHealth): Tone {
  const words = health.source === 'bundle' ? health.fold.worst : health.status;
  if (words === 'Healthy') return 'ok';
  if (words === 'Degraded' || words === 'Missing') return 'err';
  if (words === 'Progressing' || words === 'Suspended') return 'warn';
  return 'neutral';
}

/** The fold as the CLI's health cell words it: the worst word verbatim when the bundle agrees. */
function bundleWords(fold: BundleHealth): string {
  let cell =
    fold.worstCount === fold.total ? fold.worst : `${fold.worst} ${fold.worstCount}/${fold.total}`;
  if (fold.pinned > 0 && fold.worst !== 'Suspended') cell += ` · ${fold.pinned} pinned`;
  return cell;
}

/** The typed verdict's words; a registration Argo CD has not health-checked is Unknown.
 *  Exported for the drill-in (WI-1058), which words its facts with the same projection. */
export function healthWords(health: AppListHealth): string {
  if (health.source === 'bundle') return bundleWords(health.fold);
  return health.status ?? 'Unknown';
}

/** The unmeasured marker this repo already uses — never 0, which would read as broken.
 *  Exported for the drill-in (WI-1058). */
export const UNMEASURED = '—';

const UNMEASURED_NOTE =
  '— means not measured: Argo CD has not synced that registration once, so there is no workload count. It is not zero.';

/** HEALTH's own limit, as the CLI's footer says it; no pod fact is claimed here. */
const HEALTH_NOTE =
  "HEALTH is Argo CD's verdict on each registration's Application CRs — it does not see pod state.";

/** The env a row names, as the CLI words it: `(base)` for a base-only deploy.
 *  Exported for the drill-in (WI-1058), which words its facts with the same projection. */
export const envCell = (row: AppListRow): string => row.env ?? '(base)';

/**
 * The rows the local filters keep, and nothing else: a name substring (case-insensitive,
 * over the row's own name), one environment the rows themselves name, and the pins the
 * bundle fold carries. `null` facts filter honestly — a null name matches an empty query
 * only, and `(base)` is the null env's own word.
 */
function filteredRows(
  rows: readonly AppListRow[],
  name: string,
  env: string,
  pinnedOnly: boolean,
): AppListRow[] {
  const query = name.trim().toLowerCase();
  return rows.filter((row) => {
    if (query !== '' && !(row.name ?? '').toLowerCase().includes(query)) return false;
    if (env !== 'all' && envCell(row) !== env) return false;
    if (pinnedOnly && !(row.health.source === 'bundle' && row.health.fold.pinned > 0)) return false;
    return true;
  });
}

/** The environments the rows themselves name, in first-seen order — nothing invented. */
function envOptions(rows: readonly AppListRow[]): string[] {
  const seen: string[] = [];
  for (const row of rows) {
    const env = envCell(row);
    if (!seen.includes(env)) seen.push(env);
  }
  return seen;
}

/**
 * The columns; the name cell carries the row's one affordance where the host wired an open
 * (WI-1058): a real button whose accessible name is the registration's own name. A null
 * name is no navigation — it stays the honest `?`, and no button is rendered for it.
 */
function columnsFor(
  onOpen: ((registration: string) => void) | undefined,
): readonly DataColumn<AppListRow>[] {
  return [
    {
      id: 'name',
      header: 'Registration',
      sortValue: (row) => row.name,
      cell: (row) => {
        const words = row.name ?? '?';
        if (onOpen === undefined || row.name === null) return words;
        const name = row.name;
        return (
          <Button variant="ghost" onClick={() => onOpen(name)}>
            {words}
          </Button>
        );
      },
    },
    {
      id: 'env',
      header: 'Environment',
      sortValue: (row) => row.env,
      cell: (row) => envCell(row),
    },
    {
      id: 'namespace',
      header: 'Namespace',
      sortValue: (row) => row.destinationNamespace,
      cell: (row) => row.destinationNamespace ?? '?',
    },
    {
      // The row's repo URL as the projection already displayed it (WI-1158): the
      // scheme-stripped, userinfo-free display fact — the only repo fact the read
      // carries, so the cell renders it and nothing else. A registration with no
      // recorded repo URL is the honest `?`, never an invented address.
      id: 'repo',
      header: 'Repo',
      sortValue: (row) => row.repo,
      cell: (row) => row.repo ?? '?',
    },
    {
      id: 'workloads',
      header: 'Workloads',
      align: 'end',
      width: '96px',
      sortValue: (row) => row.workloads,
      cell: (row) => (row.workloads === null ? UNMEASURED : String(row.workloads)),
    },
    {
      id: 'sync',
      header: 'Sync',
      sortValue: (row) => row.sync,
      cell: (row) => row.sync ?? 'Unknown',
    },
    {
      id: 'health',
      header: 'Health',
      // No sortValue: a rank over Argo's own words would be a verdict of our own.
      cell: (row) => {
        const words = healthWords(row.health);
        return (
          <StatusPill tone={healthTone(row.health)} dot size={20}>
            {words}
          </StatusPill>
        );
      },
    },
  ];
}

/** The default sort names no sortable column: the rows stay in the order the cluster listed. */
const CLUSTER_ORDER: SortState = { column: 'registration', direction: 'ascending' };

/** The filters and the table: only a reached read with rows gets here. */
function Table({
  rows,
  onOpen,
}: {
  rows: readonly AppListRow[];
  onOpen: ((registration: string) => void) | undefined;
}) {
  const [name, setName] = useState('');
  const [env, setEnv] = useState('all');
  const [pinnedOnly, setPinnedOnly] = useState(false);
  const [sort, setSort] = useState<SortState>(CLUSTER_ORDER);
  const pinnedId = useId();
  const shown = filteredRows(rows, name, env, pinnedOnly);
  const unmeasured = shown.some((row) => row.workloads === null);
  return (
    <>
      {/* The local filter row: a factual view of the rows this read answered, no call in any control. */}
      <div style={{ display: 'flex', flexWrap: 'wrap', alignItems: 'center', gap: 12 }}>
        <TextField
          label="Filter by name"
          value={name}
          onChange={setName}
          background="surface"
          style={{ width: 220 }}
        />
        <ChipSelect<string>
          legend="Environment"
          value={env}
          options={[
            { value: 'all', label: 'All environments' },
            ...envOptions(rows).map((option) => ({ value: option, label: option })),
          ]}
          onChange={setEnv}
        />
        <span style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}>
          <Switch
            id={pinnedId}
            checked={pinnedOnly}
            onChange={setPinnedOnly}
            label="Pinned to a digest only"
          />
          <label htmlFor={pinnedId}>Pinned only</label>
        </span>
        <span style={{ color: 'var(--fg-faint)', fontSize: 12 }}>
          {shown.length === rows.length
            ? `${rows.length} ${rows.length === 1 ? 'registration' : 'registrations'}`
            : `${shown.length} of ${rows.length} shown`}
        </span>
      </div>
      <DataTable<AppListRow>
        label="Applications"
        columns={columnsFor(onOpen)}
        rows={shown}
        rowKey={(row) =>
          `${row.name ?? '?'}/${row.destinationNamespace ?? '?'}/${row.env ?? ''}/${row.repo ?? ''}`
        }
        sort={sort}
        onSort={setSort}
        empty="No applications match this filter."
      />
      <p style={{ margin: 0, color: 'var(--fg-faint)', fontSize: 12 }} role="note">
        {HEALTH_NOTE}
        {unmeasured && ` ${UNMEASURED_NOTE}`}
      </p>
    </>
  );
}

/** The reached read's body: the honest empty, or the filters and the table. The empty's
 *  words are the scope's own (WI-1158) — what the read asked is what emptiness means:
 *  the default words stay byte-for-byte, a custom project names itself, all-projects
 *  says so, and a dropped label filter says the emptiness is EVERY registration's. */
function Rows({
  rows,
  scope,
  onOpen,
  onAdd,
}: {
  rows: AppListRow[];
  scope: AppListScope;
  onOpen: ((registration: string) => void) | undefined;
  onAdd: (() => void) | undefined;
}) {
  if (rows.length === 0) {
    // The healthy empty list — the read's own `[]`, never a filtered table and never a
    // stand-in for an access failure or an unmeasured count. The host-wired Add is the
    // one way on from here; without it the empty advertises nothing.
    const where = scope.allProjects
      ? 'in any AppProject'
      : `in AppProject '${scope.project.trim() === '' ? 'apps' : scope.project.trim()}'`;
    return (
      <StatePanel
        tone="neutral"
        title={`${scope.allManaged ? 'No Applications' : 'No apprafter-managed Applications'} ${where}`}
        text="The cluster was reached and answered an empty list — nothing failed and nothing is filtered out."
        {...(onAdd !== undefined && {
          actions: <Button onClick={onAdd}>Add application</Button>,
        })}
      />
    );
  }
  return <Table rows={rows} onOpen={onOpen} />;
}

/** The page body, gated by the read exactly as the Overview's is by its status read. */
function Body(props: AppsScreenProps) {
  const { target, now, lastContact, actions, read, fetching, polling, refreshOpen } = props;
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
    return <StatePanel icon={SpinnerGapIcon} spin title="Reading applications…" />;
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
  // table, whatever the read may have carried — "could not read" is never "no applications".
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
    // A reached read that answers no report is an honest gap, never a healthy empty.
    return (
      <StatePanel
        tone="neutral"
        title="No application list in this read"
        text="The cluster was reached, but this read answered no report: nothing is inferred here."
      />
    );
  }
  return (
    <Rows
      rows={value.report}
      scope={props.scope}
      onOpen={props.onOpenRegistration}
      onAdd={props.onAddApplication}
    />
  );
}

/** The scope controls (WI-1158): the AppProject the reads ask for, the all-projects
 *  drop, and the include-unmanaged drop. These are the READS' own selectors — the page
 *  makes no call here, the host re-scopes and the identity changes; the note says what
 *  the scope is and is not (a read scope, never a write authority). */
function ScopeControls({
  scope,
  onScopeChange,
}: {
  scope: AppListScope;
  onScopeChange: (scope: AppListScope) => void;
}): ReactNode {
  const allProjectsId = useId();
  const allManagedId = useId();
  return (
    <fieldset
      aria-label="List scope"
      style={{
        border: 0,
        margin: 0,
        padding: 0,
        display: 'flex',
        flexWrap: 'wrap',
        alignItems: 'center',
        gap: 12,
      }}
    >
      <TextField
        label="AppProject"
        value={scope.allProjects ? '' : scope.project}
        onChange={(project) => onScopeChange({ ...scope, project })}
        disabled={scope.allProjects}
        background="surface"
        style={{ width: 180 }}
      />
      <span style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}>
        <Switch
          id={allProjectsId}
          checked={scope.allProjects}
          onChange={(allProjects) => onScopeChange({ ...scope, allProjects })}
          label="List every AppProject"
        />
        <label htmlFor={allProjectsId}>All projects</label>
      </span>
      <span style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}>
        <Switch
          id={allManagedId}
          checked={scope.allManaged}
          onChange={(allManaged) => onScopeChange({ ...scope, allManaged })}
          label="Include unmanaged Applications"
        />
        <label htmlFor={allManagedId}>Include unmanaged</label>
      </span>
      <span style={{ color: 'var(--fg-faint)', fontSize: 12 }}>
        What the list and a row's details read — never what a write may touch.
      </span>
    </fieldset>
  );
}

export function AppsScreen(props: AppsScreenProps): ReactNode {
  const { onAddApplication, onValidateManifest, onScaffoldProject, liveControl, scope } = props;
  // The header's own words are the scope's (WI-1158): the default words stay exactly
  // as they were, the other visibilities name themselves.
  const project = scope.project.trim() === '' ? 'apps' : scope.project.trim();
  const scopeWords = scope.allProjects ? 'in every AppProject' : `in AppProject '${project}'`;
  const sub = `The registrations Argo CD runs ${scopeWords}${
    scope.allManaged ? ', unmanaged Applications included' : ''
  } — one row per registration, its bundle's size, its sync and Argo CD's own verdict.`;
  return (
    <div className="page">
      <PageHeader
        title="Applications"
        size={22}
        sub={sub}
        actions={
          onAddApplication === undefined &&
          onValidateManifest === undefined &&
          onScaffoldProject === undefined &&
          liveControl === undefined ? undefined : (
            <>
              {onScaffoldProject !== undefined && (
                <Button onClick={onScaffoldProject}>Scaffold project…</Button>
              )}
              {onValidateManifest !== undefined && (
                <Button onClick={onValidateManifest}>Validate manifest…</Button>
              )}
              {onAddApplication !== undefined && (
                <Button onClick={onAddApplication}>Add application</Button>
              )}
              {liveControl}
            </>
          )
        }
      />
      <ScopeControls scope={props.scope} onScopeChange={props.onScopeChange} />
      <Body {...props} />
    </div>
  );
}
