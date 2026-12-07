// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Approvals page (D.7, WI-1180): one target's whole MigrationPlans list as a table of
// the rows `apprafter migration list` prints — EVERY plan in EVERY namespace, EVERY phase,
// in the order the cluster listed them, because the operator prunes terminal plans lazily
// and the page must show the same truth the table shows. The read gates everything, as the
// Applications list's does: a pending read is the reading panel, a rejected read is the
// couldn't-read panel, and a non-reached cluster is its access state with no table under it
// — a partial or refused access is never dressed up as "no plans", and a reached empty
// list is its own honest zero. Every cell is the row's own fact: an absent namespace,
// name, scope or classification is the unmeasured `?`/`—` — never an invented word — and
// the phase is the row's own (`pending-approval` is what the CLI prints for a plan whose
// controller has written no status yet; it is a waiting shape, never a verdict of safety).
//
// The rows' ONE control is the exact-address button the host may wire (D.7): a read-only
// jump to that namespace+name's own plan page, nothing else — a row with no identity
// navigates nowhere and stays its honest `?`. There is NO decision control anywhere: no
// approve, no reject, nothing write-shaped. The note says approve stays with the CLI and
// leaves reject to the plan's own page: whether a reject exists at all is the plan
// scope's own rule (WI-1187), not the list's to promise. No query, no effect, no
// transport, no clock of its own; the `liveControl` is a header slot the host injects.
import { type ReactNode, useState } from 'react';
import { Button } from '../../components/Button';
import { type DataColumn, DataTable, type SortState } from '../../components/DataTable';
import { SpinnerGapIcon } from '../../components/icons';
import { PageHeader } from '../../components/PageHeader';
import { StatePanel } from '../../components/StatePanel';
import type { LiveRead } from '../../ipc/generated/LiveRead';
import type { MigrationPlanRow } from '../../ipc/generated/MigrationPlanRow';
import type { UiError } from '../../ipc/generated/UiError';
import { type AccessActions, AccessState, ReadErrorState } from '../access/AccessState';

export interface ApprovalsScreenProps {
  /** The read target's name, for the access panels' titles. */
  readonly target: string;
  /** The last contact that succeeded before this read: `null` is never shown as 0. */
  readonly lastContact: number | null;
  /** The clock this page ages instants against — the host's, never an ambient one. */
  readonly now: number;
  readonly actions: AccessActions;
  /**
   * The one migration-plans read, already made: the page's primary gate. Local
   * presentation state only — not a new IPC envelope or contract.
   */
  readonly read:
    | { readonly status: 'pending' }
    | { readonly status: 'error'; readonly error: UiError }
    | { readonly status: 'ready'; readonly value: LiveRead<MigrationPlanRow[]> };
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
   * The row's one affordance (D.7): the host's open of that exact namespace+name's plan
   * page. Wired, each identified row's name cell is a real button carrying the row's own
   * address; a row with neither half navigates nowhere and stays its honest `?`. Absent,
   * the cell is plain text — the page advertises no jump it cannot make.
   */
  readonly onOpenPlan?: (namespace: string, name: string) => void;
  /** A header action slot the host injects; absent, it invents no Live state. */
  readonly liveControl?: ReactNode;
}

/** The unmeasured marker this repo already uses — never 0 or an invented word. */
const UNMEASURED = '—';

/**
 * The columns: the same facts the CLI's table prints, in its order — NAMESPACE, NAME,
 * SCOPE, CLASSIFICATION, PHASE. The name cell carries the row's one affordance where the
 * host wired an open AND the row carries both halves of its address.
 */
function columnsFor(
  onOpen: ((namespace: string, name: string) => void) | undefined,
): readonly DataColumn<MigrationPlanRow>[] {
  return [
    {
      id: 'namespace',
      header: 'Namespace',
      sortValue: (row) => row.namespace,
      cell: (row) => row.namespace ?? '?',
    },
    {
      id: 'name',
      header: 'Name',
      sortValue: (row) => row.name,
      cell: (row) => {
        const words = row.name ?? '?';
        if (onOpen === undefined || row.namespace === null || row.name === null) return words;
        const namespace = row.namespace;
        const name = row.name;
        return (
          // The accessible name is the row's whole address: two equal names in
          // different namespaces are two different buttons, never confused.
          <Button
            variant="ghost"
            aria-label={`${namespace}/${name}`}
            onClick={() => onOpen(namespace, name)}
          >
            {words}
          </Button>
        );
      },
    },
    {
      id: 'scope',
      header: 'Scope',
      sortValue: (row) => row.scope,
      cell: (row) => row.scope ?? '?',
    },
    {
      id: 'classification',
      header: 'Classification',
      sortValue: (row) => row.classification,
      cell: (row) => (
        <span title={row.classification === null ? 'No classification recorded' : undefined}>
          {row.classification ?? UNMEASURED}
        </span>
      ),
    },
    {
      id: 'phase',
      header: 'Phase',
      sortValue: (row) => row.phase,
      cell: (row) => row.phase,
    },
  ];
}

/** The default sort names no sortable column: the rows stay in the order the cluster listed. */
const CLUSTER_ORDER: SortState = { column: 'cluster', direction: 'ascending' };

/** The reached read's body: the honest empty, or the table. The empty's words are the
 *  CLI's own — the read asked for every namespace, so emptiness means the cluster holds
 *  no MigrationPlan at all, whatever the phase. */
function Rows({
  rows,
  onOpen,
}: {
  rows: MigrationPlanRow[];
  onOpen: ((namespace: string, name: string) => void) | undefined;
}) {
  // The sort is local over the rows the read answered; the cluster's order is the
  // default (the sentinel column names nothing sortable).
  const [sort, setSort] = useState<SortState>(CLUSTER_ORDER);
  if (rows.length === 0) {
    // The healthy empty list — the read's own `[]`, never a stand-in for an access
    // failure. Nothing is advertised on the way out: there is nothing to decide.
    return (
      <StatePanel
        tone="neutral"
        title="No MigrationPlans in any namespace"
        text="The cluster was reached and answered an empty list — nothing failed, nothing is waiting for a person, and nothing is filtered out."
      />
    );
  }
  return (
    <>
      <DataTable<MigrationPlanRow>
        label="Migration plans"
        columns={columnsFor(onOpen)}
        rows={rows}
        rowKey={(row) => `${row.namespace ?? '?'}/${row.name ?? '?'}/${row.phase}`}
        sort={sort}
        onSort={setSort}
        empty="No MigrationPlans match."
      />
      <p style={{ margin: 0, color: 'var(--fg-faint)', fontSize: 12 }} role="note">
        Every plan and every phase is listed — a decided plan stays until the operator's cleanup
        prunes it, exactly as `apprafter migration list` prints. Opening a plan only reads it;
        approve stays with the CLI, and a plan that cannot be rejected says so on its own page —
        with what to do instead.
      </p>
    </>
  );
}

/** The page body, gated by the read exactly as the Applications list's is. */
function Body(props: ApprovalsScreenProps) {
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
    return <StatePanel icon={SpinnerGapIcon} spin title="Reading migration plans…" />;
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
  // The reach alone decides access: a non-reached cluster shows its own state and no
  // table, whatever the read may have carried — "could not read" is never "no plans",
  // and a refused list is its own visible state, never an empty table.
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
        title="No plan list in this read"
        text="The cluster was reached, but this read answered no report: nothing is inferred here."
      />
    );
  }
  return <Rows rows={value.report} onOpen={props.onOpenPlan} />;
}

export function ApprovalsScreen(props: ApprovalsScreenProps): ReactNode {
  const { liveControl } = props;
  return (
    <div className="page">
      <PageHeader
        title="Approvals"
        size={22}
        sub={`The MigrationPlans ${props.target}'s cluster is holding for a person — every phase, every namespace, the same rows \`apprafter migration list\` prints. Reading a plan changes nothing.`}
        actions={liveControl}
      />
      <Body {...props} />
    </div>
  );
}
