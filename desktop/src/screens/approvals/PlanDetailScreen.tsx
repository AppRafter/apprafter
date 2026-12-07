// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// One exact MigrationPlan's read-only page (D.7, WI-1180): the detail the point GET at
// this exact namespace+name answered — never a bare-name search, so the page can only
// ever show the plan its list row addressed. The whole typed answer moves through the
// states exactly as Core carried it: a vanished plan (pruned between the list and this
// page) is a REACHED `missing` — its own state, never a transport failure and never a
// fabricated detail — and a found plan's facts render whole: the identity and phase
// (absence carried as absence, never a phase invented), the scope, the trigger with its
// approval-content hash (or the explicit warning that none is recorded — a missing or
// empty hash is NOT a match and never evidence of safety), the rolled-up risk facts, the
// WHOLE ordered `changes[]`, and the execution steps.
//
// From/to render the value distinction the wire carries: an explicit JSON `null` renders
// as `null` (a recorded value — a change TO null is a fact), while an OMITTED half
// renders as the unmeasured `—` (an unrecorded half is not a change to null); `false`,
// `0`, and nesting render as the values they are. No decision control exists anywhere on
// this page: approve/reject stay CLI-only in this slice — the page says so where a
// reader would look for the action.
import { type ReactNode, useState } from 'react';
import { Button } from '../../components/Button';
import { type DataColumn, DataTable, type SortState } from '../../components/DataTable';
import { SpinnerGapIcon } from '../../components/icons';
import { PageHeader } from '../../components/PageHeader';
import { StatePanel } from '../../components/StatePanel';
import { StatusPill } from '../../components/StatusPill';
import type { LiveRead } from '../../ipc/generated/LiveRead';
import type { NamedPlan } from '../../ipc/generated/NamedPlan';
import type { PlanChange } from '../../ipc/generated/PlanChange';
import type { JsonValue } from '../../ipc/generated/serde_json/JsonValue';
import type { UiError } from '../../ipc/generated/UiError';
import { type AccessActions, AccessState, ReadErrorState } from '../access/AccessState';

export interface PlanDetailScreenProps {
  /** The read target's name, for the access panels' titles. */
  readonly target: string;
  /** The exact address this page opened — the list row's own, never a re-search. */
  readonly namespace: string;
  readonly name: string;
  /** The last contact that succeeded before this read: `null` is never shown as 0. */
  readonly lastContact: number | null;
  /** The clock this page ages instants against — the host's, never an ambient one. */
  readonly now: number;
  readonly actions: AccessActions;
  /** The one exact-plan read, already made: the page's primary gate. */
  readonly read:
    | { readonly status: 'pending' }
    | { readonly status: 'error'; readonly error: UiError }
    | { readonly status: 'ready'; readonly value: LiveRead<NamedPlan> };
  /** The read is in flight right now — its poll or a manual refresh. */
  readonly fetching: boolean;
  /** The read's polling gate (the tab, the Live switch, the window, the saved pause). */
  readonly polling: boolean;
  /**
   * When this page last had a REACHED read, as that read's own `at`; a later failure
   * retains it, and `null` is never shown as 0 or "just now".
   */
  readonly lastReadAt: number | null;
  /** The manual Refresh can actually start a read now. */
  readonly refreshOpen: boolean;
  /** Back to the section's list: the host's own navigation, nothing else. */
  readonly onBack: () => void;
  /** A header action slot the host injects; absent, it invents no Live state. */
  readonly liveControl?: ReactNode;
}

/** The unmeasured marker this repo already uses — an OMITTED half, never 0 or null. */
const UNMEASURED = '—';

/**
 * One wire value's own words: an omitted property is `—` (absent, NOT null); an
 * explicit JSON `null` is `null`; `false`, `0`, strings and nesting are themselves —
 * structured values compact JSON, exactly the data, nothing prettified into something
 * else.
 */
export function renderValue(value: JsonValue | undefined): string {
  if (value === undefined) return UNMEASURED;
  if (value === null) return 'null';
  if (typeof value === 'string') return value;
  if (typeof value === 'number' || typeof value === 'boolean') return String(value);
  return JSON.stringify(value);
}

/** Whether a wire half was OMITTED (no property) rather than carried — the cell's
 *  title says which, so `—` never reads as a recorded value. */
export function omitted(value: JsonValue | undefined): boolean {
  return value === undefined;
}

/** The value cell: the value's own words, with the omission said where it is one. */
function ValueCell({ value, label }: { value: JsonValue | undefined; label: string }) {
  if (omitted(value)) {
    return (
      <span title={`${label}: not recorded — an absent half is not a change to null`}>
        {UNMEASURED}
      </span>
    );
  }
  return <code>{renderValue(value)}</code>;
}

/** The hash fact: the plan's own approval-content hash, or the explicit absence —
 *  which is NEVER read as a match or as safety. */
function HashFact({ hash }: { hash: string | null }): ReactNode {
  if (hash === null) {
    return (
      <StatusPill tone="warn" dot size={20}>
        No approvedSpecHash recorded — a legacy plan; an absent or empty hash is NOT a match and
        re-gates the change.
      </StatusPill>
    );
  }
  if (hash === '') {
    return (
      <StatusPill tone="warn" dot size={20}>
        Recorded hash is empty — treated as no match; the change re-gates.
      </StatusPill>
    );
  }
  return (
    <span style={{ display: 'inline-flex', alignItems: 'center', gap: 8 }}>
      <code>{hash}</code>
      <span style={{ color: 'var(--fg-faint)', fontSize: 12 }}>
        the approval content hash this plan was cut for
      </span>
    </span>
  );
}

/** The changes table: the WHOLE ordered `spec.changes[]` — every detected candidate,
 *  not just the trigger's primary — each row its type, field, classification, severity
 *  and its from → to as the wire carried them. The sort is local over the rows the
 *  read answered; the recorded order is the default. */
function ChangesTable({ changes }: { changes: PlanChange[] }): ReactNode {
  const [sort, setSort] = useState<SortState>({ column: 'recorded', direction: 'ascending' });
  const columns: readonly DataColumn<PlanChange>[] = [
    {
      id: 'type',
      header: 'Type',
      sortValue: (change) => change.changeType,
      cell: (change) => change.changeType ?? '?',
    },
    {
      id: 'field',
      header: 'Field',
      sortValue: (change) => change.field,
      cell: (change) => change.field ?? '?',
    },
    {
      id: 'classification',
      header: 'Classification',
      sortValue: (change) => change.classification,
      cell: (change) => change.classification ?? UNMEASURED,
    },
    {
      id: 'severity',
      header: 'Severity',
      align: 'end',
      sortValue: (change) => change.severity,
      cell: (change) => (change.severity === null ? UNMEASURED : String(change.severity)),
    },
    {
      id: 'from',
      header: 'From',
      cell: (change) => <ValueCell value={change.from} label="from" />,
    },
    {
      id: 'to',
      header: 'To',
      cell: (change) => <ValueCell value={change.to} label="to" />,
    },
  ];
  return (
    <DataTable<PlanChange>
      label="Detected changes"
      columns={columns}
      rows={changes}
      rowKey={(change) => `${change.changeType ?? '?'}/${change.field ?? '?'}`}
      sort={sort}
      onSort={setSort}
      empty="No changes recorded — a legacy plan's silence is not evidence of safety."
    />
  );
}

/** The found plan's body: identity, scope, trigger, risks, the whole change set, steps. */
function PlanBody({ detail }: { detail: Extract<NamedPlan, { plan: 'found' }>['detail'] }) {
  const app = detail.scope.application;
  const credential = detail.scope.sourceCredential;
  const phaseWords = detail.phase ?? 'none recorded yet — the plan is waiting';
  return (
    <>
      <section style={{ display: 'grid', gap: 6 }}>
        <h2 style={{ margin: 0, fontSize: 16 }}>Identity</h2>
        <div style={{ display: 'flex', flexWrap: 'wrap', gap: 16 }}>
          <span>
            Namespace: <code>{detail.namespace ?? '?'}</code>
          </span>
          <span>
            Name: <code>{detail.name ?? '?'}</code>
          </span>
          <span>
            Phase:{' '}
            <StatusPill tone={detail.phase === null ? 'warn' : 'neutral'} dot size={20}>
              {phaseWords}
            </StatusPill>
          </span>
          {detail.created !== null && (
            <span>
              Created: <code>{detail.created}</code>
            </span>
          )}
          {detail.approvedAt !== null && (
            <span>
              Approved at: <code>{detail.approvedAt}</code>
            </span>
          )}
          {detail.approvedBy !== null && (
            <span>
              Approved by: <code>{detail.approvedBy}</code>
            </span>
          )}
        </div>
      </section>
      <section style={{ display: 'grid', gap: 6 }}>
        <h2 style={{ margin: 0, fontSize: 16 }}>Scope</h2>
        <div style={{ display: 'flex', flexWrap: 'wrap', gap: 16 }}>
          <span>
            Type: <code>{detail.scope.scopeType ?? '?'}</code>
          </span>
          {app !== null && (
            <span>
              Application: <code>{app.name ?? '?'}</code> in <code>{app.namespace ?? '?'}</code>
              {', environment '}
              <code>
                {app.environment === null
                  ? '?'
                  : app.environment === ''
                    ? '(base)'
                    : app.environment}
              </code>
            </span>
          )}
          {detail.scope.components.length > 0 && (
            <span>
              Components:{' '}
              {detail.scope.components.map((component) => (
                <code key={component} style={{ marginRight: 6 }}>
                  {component}
                </code>
              ))}
            </span>
          )}
          {credential !== null && (
            <span>
              Source credential: <code>{credential.name ?? '?'}</code> in{' '}
              <code>{credential.namespace ?? '?'}</code>
            </span>
          )}
        </div>
      </section>
      <section style={{ display: 'grid', gap: 6 }}>
        <h2 style={{ margin: 0, fontSize: 16 }}>Trigger</h2>
        <div style={{ display: 'flex', flexWrap: 'wrap', alignItems: 'center', gap: 16 }}>
          <span>
            Type: <code>{detail.trigger.triggerType ?? '?'}</code>
          </span>
          <span>
            Field: <code>{detail.trigger.field ?? '?'}</code>
          </span>
          <span>
            From: <ValueCell value={detail.trigger.from} label="from" />
          </span>
          <span>
            To: <ValueCell value={detail.trigger.to} label="to" />
          </span>
        </div>
        <HashFact hash={detail.trigger.approvedSpecHash} />
      </section>
      <section style={{ display: 'grid', gap: 6 }}>
        <h2 style={{ margin: 0, fontSize: 16 }}>Risks</h2>
        <div style={{ display: 'flex', flexWrap: 'wrap', alignItems: 'center', gap: 16 }}>
          <span>
            Primary: <code>{detail.risks.classification ?? `${UNMEASURED} (none recorded)`}</code>
          </span>
          <span style={{ display: 'inline-flex', gap: 6, alignItems: 'center' }}>
            Roll-up:
            {detail.risks.classifications.length === 0 ? (
              <span style={{ color: 'var(--fg-faint)', fontSize: 12 }}>
                none recorded — the set's absence is not evidence of safety
              </span>
            ) : (
              detail.risks.classifications.map((classification) => (
                <StatusPill key={classification} tone="neutral" size={20}>
                  {classification}
                </StatusPill>
              ))
            )}
          </span>
          {detail.risks.estimatedDowntime !== null && (
            <span>
              Estimated downtime: <code>{detail.risks.estimatedDowntime}</code>
            </span>
          )}
          {detail.risks.dataVolume !== null && (
            <span>
              Data volume: <code>{detail.risks.dataVolume}</code>
            </span>
          )}
          <span>
            Reversible:{' '}
            <code>
              {detail.risks.reversible === null
                ? `${UNMEASURED} (not recorded)`
                : detail.risks.reversible
                  ? 'yes'
                  : 'no'}
            </code>
          </span>
          <span>
            Requires full backup:{' '}
            <code>
              {detail.risks.requiresFullBackup === null
                ? `${UNMEASURED} (not recorded)`
                : detail.risks.requiresFullBackup
                  ? 'yes'
                  : 'no'}
            </code>
          </span>
        </div>
      </section>
      <section style={{ display: 'grid', gap: 6 }}>
        <h2 style={{ margin: 0, fontSize: 16 }}>
          Changes ({detail.changes.length} {detail.changes.length === 1 ? 'entry' : 'entries'}, in
          the order the controller recorded)
        </h2>
        <ChangesTable changes={detail.changes} />
      </section>
      <section style={{ display: 'grid', gap: 6 }}>
        <h2 style={{ margin: 0, fontSize: 16 }}>Plan steps</h2>
        {detail.planSteps.length === 0 ? (
          <p style={{ margin: 0, color: 'var(--fg-faint)', fontSize: 12 }} role="note">
            No execution steps recorded.
          </p>
        ) : (
          <ol style={{ margin: 0, paddingLeft: 20 }}>
            {detail.planSteps.map((step, index) => (
              <li key={step.step ?? index}>
                {step.action ?? '?'}
                {step.estimatedDuration !== null && (
                  <span style={{ color: 'var(--fg-faint)', fontSize: 12 }}>
                    {' '}
                    · {step.estimatedDuration}
                  </span>
                )}
                {step.reversible !== null && (
                  <span style={{ color: 'var(--fg-faint)', fontSize: 12 }}>
                    {step.reversible ? ' · reversible' : ' · not reversible'}
                  </span>
                )}
              </li>
            ))}
          </ol>
        )}
      </section>
      <p style={{ margin: 0, color: 'var(--fg-faint)', fontSize: 12 }} role="note">
        This page reads only. Approve and reject stay with the CLI (`apprafter migration …`);
        nothing here writes.
      </p>
    </>
  );
}

/** The page body, gated by the read; a vanished plan is its own reached state. */
function Body(props: PlanDetailScreenProps) {
  const { target, now, lastContact, actions, read, fetching, polling, refreshOpen } = props;
  if (read.status === 'pending') {
    if (!fetching && !polling && refreshOpen) {
      return (
        <StatePanel
          tone="neutral"
          title="Not read yet"
          text="The Live switch is paused and this page has read nothing so far. Press Refresh to read it now."
        />
      );
    }
    return <StatePanel icon={SpinnerGapIcon} spin title="Reading the plan…" />;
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
    return (
      <StatePanel
        tone="neutral"
        title="No plan answer in this read"
        text="The cluster was reached, but this read answered no report: nothing is inferred here."
      />
    );
  }
  if (value.report.plan === 'missing') {
    // A reached `missing`: the exact get answered and found nothing — the plan was
    // pruned between the list and this page (or the row was stale). Its own state,
    // never a failure and never another namespace's plan.
    return (
      <StatePanel
        tone="neutral"
        title={`No MigrationPlan at ${props.namespace}/${props.name}`}
        text="The exact get answered and found nothing — the operator may have pruned the plan between the list and this page. Nothing is inferred, and no other plan is shown in its place."
        actions={<Button onClick={props.onBack}>Back to the list</Button>}
      />
    );
  }
  return <PlanBody detail={value.report.detail} />;
}

export function PlanDetailScreen(props: PlanDetailScreenProps): ReactNode {
  const { liveControl } = props;
  return (
    <div className="page">
      <PageHeader
        title={`${props.namespace}/${props.name}`}
        size={22}
        sub={`The MigrationPlan's own facts, as ${props.target}'s cluster carries them — read only.`}
        actions={
          <>
            <Button variant="ghost" onClick={props.onBack}>
              Back to the list
            </Button>
            {liveControl}
          </>
        }
      />
      <Body {...props} />
    </div>
  );
}
