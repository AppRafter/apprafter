// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The bundle overview (WI-1161): the multi-workload summary the CLI prints — every
// workload's phase, effective image and ready/total pods, from at most two
// namespace-scoped bulk reads — as its own focused component on the status page.
//
// The typed answer's shapes are rendered, never folded: an answer predating the overview
// says so; `not_requested` says the read was an exact one (a picked or single workload)
// and no bulk namespace list ran; `no_workloads` says nothing was reported — never a sync
// verdict; `mixed_namespaces` says no safe namespace existed, none was guessed and NO
// all-namespaces search ran (the per-workload drill-in above is the exact view);
// `read` renders the table. Inside `read` the two bulk reads are INDEPENDENT facts: a
// refused CR list leaves PHASE/IMAGE unmeasured while the pod counts stand, and a refused
// pod list leaves PODS unmeasured while the CR facts stand — a denial is never rendered
// as a zero, and a listed zero (0/0) stays visibly a zero, the measurement it is.
// Every row's name is the exact drill-in ask: a real button that changes the read's
// identity to that workload, disabled while it is the one already carried.
import type { ReactNode } from 'react';
import { Button } from '../../../components/Button';
import { Card } from '../../../components/Card';
import { type DataColumn, DataTable, type SortState } from '../../../components/DataTable';
import type { BundleSummary } from '../../../ipc/generated/BundleSummary';
import type { WorkloadSummaryRow } from '../../../ipc/generated/WorkloadSummaryRow';
import { UNMEASURED } from '../AppsScreen';
import { kubeWords } from './kubeWords';

export interface WorkloadOverviewProps {
  /** The composed read's overview fact; `undefined` is an answer predating it. */
  readonly bundle: BundleSummary | undefined;
  /** The workload pick this read carried, if any — a row's ask for it is done. */
  readonly picked: string | null;
  /** Ask the wire again with this exact workload (a new identity, a new read). */
  readonly onChooseWorkload: (name: string) => void;
}

/** The row's drill-in cell: the workload's own name, as the exact ask. */
function NameCell({
  row,
  picked,
  onChooseWorkload,
}: {
  row: WorkloadSummaryRow;
  picked: string | null;
  onChooseWorkload: (name: string) => void;
}): ReactNode {
  if (picked === row.name) {
    return <span style={{ color: 'var(--fg-faint)', fontSize: 12 }}>Selected: {row.name}</span>;
  }
  return (
    <Button variant="ghost" onClick={() => onChooseWorkload(row.name)}>
      {row.name}
    </Button>
  );
}

const overviewColumns = (
  picked: string | null,
  onChooseWorkload: (name: string) => void,
): readonly DataColumn<WorkloadSummaryRow>[] => [
  {
    id: 'name',
    header: 'Workload',
    width: '180px',
    title: (row) => row.name,
    cell: (row) => <NameCell row={row} picked={picked} onChooseWorkload={onChooseWorkload} />,
  },
  {
    id: 'phase',
    header: 'Phase',
    width: '110px',
    title: (row) => row.phase ?? undefined,
    cell: (row) => row.phase ?? UNMEASURED,
  },
  {
    id: 'image',
    header: 'Image',
    title: (row) => row.image ?? undefined,
    cell: (row) => row.image ?? UNMEASURED,
  },
  {
    id: 'pods',
    header: 'Pods',
    width: '72px',
    title: (row) => (row.pods === undefined ? undefined : `${row.pods.ready}/${row.pods.total}`),
    cell: (row) => (row.pods === undefined ? UNMEASURED : `${row.pods.ready}/${row.pods.total}`),
  },
];

const OVERVIEW_NO_SORT: SortState = { column: 'name', direction: 'ascending' };

export function WorkloadOverview({
  bundle,
  picked,
  onChooseWorkload,
}: WorkloadOverviewProps): ReactNode {
  if (bundle === undefined) {
    return (
      <p style={{ margin: 0, color: 'var(--fg-faint)', fontSize: 12 }} role="note">
        This read carried no bundle-overview facts, so nothing is claimed about the whole bundle
        here — an answer predating the overview is unavailable, never an empty table.
      </p>
    );
  }
  if (bundle.bundle === 'not_requested') {
    return (
      <p style={{ margin: 0, color: 'var(--fg-faint)', fontSize: 12 }} role="note">
        No bundle overview was read: this registration was read for ONE exact workload (a picked
        workload, or its single workload read without a pick). That workload's own CR and pods are
        the exact facts below, and no bulk namespace list ran — a detail ask never asks a wider
        permission. Read the whole bundle from the Workloads list above with no pick on more than
        one workload.
      </p>
    );
  }
  if (bundle.bundle === 'no_workloads') {
    return (
      <p style={{ margin: 0, color: 'var(--fg-faint)', fontSize: 12 }} role="note">
        No AppRafter workloads were reported for this registration, so there is no workload
        overview. This is not read as a sync verdict: a synced registration can also track only
        other kinds.
      </p>
    );
  }
  if (bundle.bundle === 'mixed_namespaces') {
    return (
      <p style={{ margin: 0, color: 'var(--fg-faint)', fontSize: 12 }} role="note">
        The workloads do not share one known namespace, so no namespace-scoped overview was read:
        none was guessed, and no all-namespaces search ran. Read one workload exactly from the
        Workloads list above — that is the exact view for this bundle.
      </p>
    );
  }
  return (
    <Card title="Workload overview" note={`namespace ${bundle.namespace}`}>
      <div style={{ display: 'grid', gap: 10 }}>
        <DataTable<WorkloadSummaryRow>
          label={`Workload overview (namespace ${bundle.namespace})`}
          columns={overviewColumns(picked, onChooseWorkload)}
          rows={bundle.rows}
          rowKey={(row) => row.name}
          sort={OVERVIEW_NO_SORT}
          onSort={() => undefined}
          empty="The overview named no workload rows."
        />
        {bundle.crs.read === 'denied' ? (
          <p style={{ margin: 0, color: 'var(--fg-faint)', fontSize: 12 }} role="note">
            The workload-CR list was refused — {kubeWords(bundle.crs.reason)}. PHASE and IMAGE are
            unmeasured for every workload, never guessed.
          </p>
        ) : (
          <p style={{ margin: 0, color: 'var(--fg-faint)', fontSize: 12 }} role="note">
            PHASE and IMAGE are the workload CRs the namespace list answered; {UNMEASURED} is a
            measured absence (no phase written, no image reported, or the CR is not in the namespace
            yet), never a hidden failure.
          </p>
        )}
        {bundle.pods.read === 'denied' ? (
          <p style={{ margin: 0, color: 'var(--fg-faint)', fontSize: 12 }} role="note">
            The pod list was refused — {kubeWords(bundle.pods.reason)}. PODS is unmeasured, never
            0/0: a denial is not a zero.
          </p>
        ) : (
          <p style={{ margin: 0, color: 'var(--fg-faint)', fontSize: 12 }} role="note">
            PODS is the namespace-wide operator-pod read bucketed per workload by its label. 0/0 is
            a measured answer (nothing scheduled or scaled to zero); a refused read would say so
            above, never as a zero.
          </p>
        )}
      </div>
    </Card>
  );
}
