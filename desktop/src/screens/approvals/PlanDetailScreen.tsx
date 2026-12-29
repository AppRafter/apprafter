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
// this page, and nothing here writes. Where a reader would look for the reject action,
// the page says what this plan's OWN facts make of one (WI-1187): the scope is
// `spec.scope.type` as the object carries it — never the namespace, never an invented
// repo or commit — and a still-waiting plan gets the alternative its scope names, with
// the admission webhook's rule quoted verbatim and said to be guidance (nothing was
// sent, so no server answer is claimed): application scope reverts the reviewed change
// in the application repo and lets the Application reconciler supersede (ADR 0027);
// SourceCredential scope is NOT an app — its rule is to re-widen the credential's
// coverage in spec (ADR 0039), an approve-only scope. Platform scope's approve and
// reject both stay with the CLI — never claimed approve-only; a plan whose object names
// no scope gets no scope-specific words and no reject action; and a decided plan is not
// told to revert as if it were still actionable.
import { type ReactNode, useState } from 'react';
import { AlertCallout } from '../../components/AlertCallout';
import { Button } from '../../components/Button';
import { Card } from '../../components/Card';
import { type DataColumn, DataTable, type SortState } from '../../components/DataTable';
import { SpinnerGapIcon } from '../../components/icons';
import { KeyValueGrid, type KeyValueItem } from '../../components/KeyValueGrid';
import { PageHeader } from '../../components/PageHeader';
import { StatePanel } from '../../components/StatePanel';
import { StatusPill } from '../../components/StatusPill';
import { Tag } from '../../components/Tag';
import type { Tone } from '../../components/tone';
import type { LiveRead } from '../../ipc/generated/LiveRead';
import type { NamedPlan } from '../../ipc/generated/NamedPlan';
import type { PlanChange } from '../../ipc/generated/PlanChange';
import type { JsonValue } from '../../ipc/generated/serde_json/JsonValue';
import type { UiError } from '../../ipc/generated/UiError';
import { formatLocalTimestamp } from '../../state/timestamps';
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
  /**
   * Optional approval starter (D.7, WI-1186): only exposed by the host when mounted for
   * an interactive target session, and only enabled for plans whose phase is literally
   * `pending-approval`.
   */
  readonly onApprove?: ((detail: FoundPlanDetail) => void) | undefined;
  readonly approveDisabled?: boolean | undefined;
  /**
   * Optional platform-scope rejection starter (D.7, WI-1182): exposed only by the
   * interactive host and rendered STRICTLY for pending-approval plans whose own
   * `spec.scope.type === 'platform'` (never by namespace alone).
   */
  readonly onReject?: ((detail: FoundPlanDetail) => void) | undefined;
  readonly rejectDisabled?: boolean | undefined;
  /** A header action slot the host injects; absent, it invents no Live state. */
  readonly liveControl?: ReactNode;
  /** Render compactly inside the Master-Detail split pane without repeating page chrome. */
  readonly embedded?: boolean | undefined;
}

export type FoundPlanDetail = Extract<NamedPlan, { plan: 'found' }>['detail'];

/** The unmeasured marker this repo already uses — an OMITTED half, never 0 or null. */
const UNMEASURED = '—';

/**
 * The admission webhook's own words for the two scopes whose plans cannot reach the
 * rejected phase, verbatim (operator/admission-webhook/src/validator_migrationplan.rs
 * 345–355; the Rust `\`-continuations join with single spaces). These are quoted as
 * guidance on the page — never presented as an answer this page received.
 */
export const APPLICATION_REJECT_RULE =
  'application-scope MigrationPlans cannot be rejected; revert the Git commit in your application repo and let the Application reconciler supersede this plan (ADR 0027)';
export const SOURCECREDENTIAL_REJECT_RULE =
  'sourcecredential-scope MigrationPlans cannot be rejected; re-widen the SourceCredential coverage in your spec and let the SourceCredential reconciler supersede this plan (ADR 0039). sourcecredential-scope plans are approve-only';

/**
 * What this plan's OWN facts make of a reject (WI-1187). The scope is `spec.scope.type`
 * as the object carries it — never the namespace, never the list row's word, so a plan
 * inside `apprafter-system` is not platform by address and two equal names never share
 * a rule. The pending/decided line is the phase's: `pending-approval` — or a plan whose
 * controller has written no status yet, the shape the CLI prints as `pending-approval` —
 * is still waiting; anything else is decided and gets no actionable alternative.
 */
export type RejectStanding =
  | { readonly kind: 'application' }
  | { readonly kind: 'sourcecredential' }
  | { readonly kind: 'platform' }
  | { readonly kind: 'unnamed' }
  | { readonly kind: 'decided'; readonly phase: string };

const PENDING_APPROVAL = 'pending-approval';

/**
 * Whether a plan's recorded phase is still awaiting a human decision.
 * Matches MigrationController, admission webhook, and CLI: unset `status.phase`
 * is treated as `pending-approval`.
 */
export function isAwaitingDecision(phase: string | null): boolean {
  return phase === null || phase === PENDING_APPROVAL;
}

function detailPhaseTone(phase: string): Tone {
  const lower = phase.toLowerCase();
  if (lower.includes('pending') || lower.includes('await')) return 'warn';
  if (lower.includes('complete') || lower.includes('approv') || lower.includes('applied')) {
    return 'ok';
  }
  if (lower.includes('fail') || lower.includes('reject') || lower.includes('expir')) return 'err';
  return 'neutral';
}

function detailClassTone(classification: string | null): Tone {
  if (classification === null) return 'neutral';
  if (
    classification === 'destructive' ||
    classification === 'data-migration' ||
    classification === 'security-boundary'
  ) {
    return 'err';
  }
  if (classification === 'requires-restart' || classification === 'bounded') return 'warn';
  return 'neutral';
}

/**
 * Accurate description of what rejecting a platform-scope MigrationPlan does,
 * matching PlatformMigrationStrategy::reject + PlatformController::reconcile:
 * - When `previousSpecSnapshot.pin` is `null` (channel-following), rejecting leaves
 *   `PlatformStack.spec.pin` unpinned and holds the cluster at `from` while the
 *   rejected plan exists (it does NOT pin `spec.pin`).
 * - When `previousSpecSnapshot.pin` is a version string, rejecting restores
 *   `PlatformStack.spec.pin` to that version and cancels this upgrade.
 */
export function platformRejectEffect(
  snapshot: JsonValue | undefined,
  from?: JsonValue | undefined,
  to?: JsonValue | undefined,
): string | null {
  if (snapshot === null || typeof snapshot !== 'object' || Array.isArray(snapshot)) {
    return null;
  }
  if (!('pin' in snapshot)) return null;
  const pin = snapshot.pin;
  const fromStr = typeof from === 'string' && from.length > 0 ? from : null;
  const toStr = typeof to === 'string' && to.length > 0 ? to : null;
  if (pin === null) {
    if (fromStr !== null && toStr !== null) {
      return `keeps PlatformStack unpinned and holds the cluster at ${fromStr} (skips ${toStr} while this rejected plan exists)`;
    }
    if (fromStr !== null) {
      return `keeps PlatformStack unpinned and holds the cluster at ${fromStr} while this rejected plan exists`;
    }
    return 'keeps PlatformStack unpinned and holds this upgrade while the rejected plan exists';
  }
  if (typeof pin === 'string' && pin.length > 0) {
    return `restores PlatformStack spec.pin to ${pin} and cancels this upgrade`;
  }
  return `restores PlatformStack spec.pin to ${JSON.stringify(pin)}`;
}

export function rejectStanding(scopeType: string | null, phase: string | null): RejectStanding {
  if (phase !== null && phase !== PENDING_APPROVAL) return { kind: 'decided', phase };
  if (scopeType === 'application') return { kind: 'application' };
  if (scopeType === 'sourcecredential') return { kind: 'sourcecredential' };
  if (scopeType === 'platform') return { kind: 'platform' };
  return { kind: 'unnamed' };
}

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
export function ValueCell({ value, label }: { value: JsonValue | undefined; label: string }) {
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
 *  which is NEVER read as a match or as safety for app/sourcecredential plans.
 *  Platform-scope plans anchor rollback to `previousSpecSnapshot` instead. */
export function HashFact({
  hash,
  scopeType,
}: {
  hash: string | null;
  scopeType?: string | null | undefined;
}): ReactNode {
  if (hash === null && scopeType === 'platform') {
    return (
      <span style={{ color: 'var(--fg-faint)', fontSize: 12 }}>
        Platform-scope plans anchor rollback to <code>previousSpecSnapshot</code> rather than{' '}
        <code>approvedSpecHash</code>.
      </span>
    );
  }
  if (hash === null) {
    return (
      <AlertCallout tone="warn" title="Missing approvedSpecHash">
        <p>
          No approvedSpecHash recorded — a legacy plan; an absent or empty hash is NOT a match and
          re-gates the change.
        </p>
      </AlertCallout>
    );
  }
  if (hash === '') {
    return (
      <AlertCallout tone="warn" title="Empty approvedSpecHash">
        <p>Recorded hash is empty — treated as no match; the change re-gates.</p>
      </AlertCallout>
    );
  }
  return (
    <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
      <code>{hash}</code>
      <span style={{ color: 'var(--fg-faint)', fontSize: 12 }}>
        the approval content hash this plan was cut for
      </span>
    </div>
  );
}

/** The changes table: the WHOLE ordered `spec.changes[]` — every detected candidate,
 *  not just the trigger's primary — each row its type, field, classification, severity
 *  and its from → to as the wire carried them. The sort is local over the rows the
 *  read answered; the recorded order is the default. */
export function ChangesTable({
  changes,
  scopeType,
}: {
  changes: PlanChange[];
  scopeType?: string | null | undefined;
}): ReactNode {
  const [sort, setSort] = useState<SortState>({ column: 'recorded', direction: 'ascending' });
  const columns: readonly DataColumn<PlanChange>[] = [
    {
      id: 'type',
      header: 'Type',
      width: '16%',
      sortValue: (change) => change.changeType,
      cell: (change) => change.changeType ?? '?',
    },
    {
      id: 'field',
      header: 'Field',
      width: '21%',
      sortValue: (change) => change.field,
      cell: (change) => change.field ?? '?',
    },
    {
      id: 'classification',
      header: 'Classification',
      width: '21%',
      sortValue: (change) => change.classification,
      cell: (change) => change.classification ?? UNMEASURED,
    },
    {
      id: 'severity',
      header: 'Severity',
      width: '14%',
      sortValue: (change) => change.severity,
      cell: (change) => (change.severity === null ? UNMEASURED : String(change.severity)),
    },
    {
      id: 'from',
      header: 'From',
      width: '14%',
      cell: (change) => <ValueCell value={change.from} label="from" />,
    },
    {
      id: 'to',
      header: 'To',
      width: '14%',
      cell: (change) => <ValueCell value={change.to} label="to" />,
    },
  ];
  const emptyText =
    scopeType === 'platform'
      ? 'No per-component change rows were recorded on this plan; see Trigger above for the platform version transition.'
      : "No changes recorded — a legacy plan's silence is not evidence of safety.";
  return (
    <DataTable<PlanChange>
      label="Detected changes"
      columns={columns}
      rows={changes}
      rowKey={(change) => `${change.changeType ?? '?'}/${change.field ?? '?'}`}
      sort={sort}
      onSort={setSort}
      empty={emptyText}
    />
  );
}

/** The found plan's body: identity, scope, trigger, risks, the whole change set, steps. */
function PlanBody({
  detail,
  canApprove,
  canReject,
}: {
  detail: FoundPlanDetail;
  canApprove: boolean;
  canReject: boolean;
}) {
  const app = detail.scope.application;
  const credential = detail.scope.sourceCredential;
  const phaseLabel = detail.phase ?? PENDING_APPROVAL;
  const createdTs = formatLocalTimestamp(detail.created);
  const isPlatform = detail.scope.scopeType === 'platform';
  const hasPlatformUpgrade =
    isPlatform && detail.trigger.from !== undefined && detail.trigger.to !== undefined;
  const standing = rejectStanding(detail.scope.scopeType, detail.phase);
  const waiting = isAwaitingDecision(detail.phase);
  const rejectEffect =
    isPlatform && waiting
      ? platformRejectEffect(detail.previousSpecSnapshot, detail.trigger.from, detail.trigger.to)
      : null;
  const approvedTs = formatLocalTimestamp(detail.approvedAt);
  const effectiveCanApprove = canApprove && waiting;
  const effectiveCanReject = canReject && waiting;
  const summaryItems: KeyValueItem[] = [
    hasPlatformUpgrade
      ? {
          key: 'upgrade',
          label: 'Upgrade',
          value: `${renderValue(detail.trigger.from)} → ${renderValue(detail.trigger.to)}`,
          mono: true,
          wrap: true,
        }
      : {
          key: 'identity',
          label: 'Plan address',
          value: `${detail.namespace ?? '?'}/${detail.name ?? '?'}`,
          mono: true,
          wrap: true,
        },
    {
      key: 'phase',
      label: 'Phase',
      value: (
        <StatusPill tone={detailPhaseTone(phaseLabel)} dot size={20}>
          {phaseLabel}
        </StatusPill>
      ),
      title:
        detail.phase === null
          ? 'Controller has not written status.phase yet; awaiting approval'
          : undefined,
      wrap: true,
    },
    {
      key: 'classification',
      label: 'Classification',
      value: (
        <Tag tone={detailClassTone(detail.risks.classification)} variant="chip" mono>
          {detail.risks.classification ?? `${UNMEASURED} (none recorded)`}
        </Tag>
      ),
      wrap: true,
    },
    {
      key: 'created',
      label: 'Created',
      value: createdTs?.display ?? UNMEASURED,
      mono: true,
      title: createdTs?.title,
      wrap: true,
    },
  ];
  return (
    <div style={{ display: 'grid', gap: 12 }}>
      <KeyValueGrid label="Plan summary" columns={4} items={summaryItems} />

      {(detail.approvedAt !== null || detail.approvedBy !== null) && (
        <div className="approvals-summary-bar">
          {detail.approvedAt !== null && (
            <Tag variant="chip" mono>
              <span title={approvedTs?.title}>
                {`Approved at ${approvedTs?.display ?? detail.approvedAt}`}
              </span>
            </Tag>
          )}
          {detail.approvedBy !== null && (
            <Tag variant="chip" mono>
              {`Approved by ${detail.approvedBy}`}
            </Tag>
          )}
        </div>
      )}

      <Card title="Scope" note={detail.scope.scopeType ?? '?'}>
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
        {rejectEffect !== null && (
          <p style={{ margin: '10px 0 0', fontSize: 'var(--fs-sm)', color: 'var(--fg-muted)' }}>
            On reject: {rejectEffect}
          </p>
        )}
      </Card>

      <InsteadOfReject
        standing={standing}
        detail={detail}
        canApprove={effectiveCanApprove}
        canReject={effectiveCanReject}
      />

      <Card
        title="Changes"
        note={`${detail.changes.length} ${detail.changes.length === 1 ? 'entry' : 'entries'}, in controller order`}
      >
        <ChangesTable changes={detail.changes} scopeType={detail.scope.scopeType} />
      </Card>

      <div className="app-split-cols">
        <Card title="Trigger">
          <div style={{ display: 'grid', gap: 10 }}>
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
            <HashFact hash={detail.trigger.approvedSpecHash} scopeType={detail.scope.scopeType} />
          </div>
        </Card>

        <Card title="Risks">
          <div style={{ display: 'grid', gap: 8 }}>
            <div style={{ display: 'flex', flexWrap: 'wrap', alignItems: 'center', gap: 12 }}>
              <span>
                Primary:{' '}
                <code>{detail.risks.classification ?? `${UNMEASURED} (none recorded)`}</code>
              </span>
              <span
                style={{ display: 'inline-flex', gap: 6, alignItems: 'center', flexWrap: 'wrap' }}
              >
                Roll-up:
                {detail.risks.classifications.length === 0 ? (
                  isPlatform && detail.risks.classification !== null ? (
                    <StatusPill tone="neutral" size={20}>
                      {detail.risks.classification}
                    </StatusPill>
                  ) : (
                    <span style={{ color: 'var(--fg-faint)', fontSize: 12 }}>
                      none recorded — the set&apos;s absence is not evidence of safety
                    </span>
                  )
                ) : (
                  detail.risks.classifications.map((classification) => (
                    <StatusPill key={classification} tone="neutral" size={20}>
                      {classification}
                    </StatusPill>
                  ))
                )}
              </span>
            </div>
            <div style={{ display: 'flex', flexWrap: 'wrap', gap: 14, fontSize: 'var(--fs-sm)' }}>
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
          </div>
        </Card>
      </div>

      <Card title="Plan steps" note={String(detail.planSteps.length)}>
        {detail.planSteps.length === 0 ? (
          <p style={{ margin: 0, color: 'var(--fg-faint)', fontSize: 12 }} role="note">
            {isPlatform && detail.trigger.to !== undefined
              ? `No explicit steps recorded on this plan. Approving updates the platform-stack Argo CD targetRevision to ${renderValue(detail.trigger.to)}.`
              : 'No execution steps recorded.'}
          </p>
        ) : (
          <ol className="approvals-steps">
            {detail.planSteps.map((step, index) => (
              <li key={step.step ?? index} className="approvals-step">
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
      </Card>

      <p className="approvals-footer-note" style={{ margin: 0 }} role="note">
        {readNoteWords(standing, effectiveCanApprove, effectiveCanReject)}
      </p>
    </div>
  );
}

/** Where a reader would look for the reject action (WI-1187): the plan's own scope's
 *  rule, quoted verbatim from the admission webhook, and the alternative that rule
 *  names — said as guidance, never as a server answer this page received (nothing was
 *  sent). A still-waiting plan gets its scope's actionable words; a decided plan is not
 *  told to revert as if it were still actionable. */
function InsteadOfReject({
  standing,
  detail,
  canApprove,
  canReject,
}: {
  standing: RejectStanding;
  detail: FoundPlanDetail;
  canApprove: boolean;
  canReject: boolean;
}): ReactNode {
  if (standing.kind === 'decided') {
    return (
      <Card title="This plan is decided">
        <p style={{ margin: 0 }} role="note">
          Its phase is <code>{standing.phase}</code> — nothing waits for a rejection decision, and
          no revert-instead-of-reject step is offered here as if it were still actionable.
        </p>
      </Card>
    );
  }
  if (standing.kind === 'platform') {
    return (
      <Card title="Rejection for a platform-scope plan">
        <p style={{ margin: 0 }} role="note">
          {canReject && canApprove ? (
            <>
              This plan waits for a decision and targets <code>platform</code> scope: it can be
              approved or rejected above via OS confirmation (the admission webhook or RBAC still
              governs external status writes).
            </>
          ) : canApprove ? (
            <>
              This plan waits for a decision, and reject is not refused for platform scope: reject
              stays with the CLI (<code>apprafter migration reject …</code>). Pending plans can be
              approved above via OS confirmation.
            </>
          ) : (
            <>
              This plan waits for a decision, and reject is not refused for platform scope: approve
              and reject both stay with the CLI (<code>apprafter migration approve …</code>,{' '}
              <code>apprafter migration reject …</code>). This page reads only.
            </>
          )}
        </p>
      </Card>
    );
  }
  if (standing.kind === 'unnamed') {
    return (
      <Card title="Reject and this plan’s unnamed scope">
        <p style={{ margin: 0 }} role="note">
          This plan waits for a decision, but its object names no scope type, so this page offers no
          scope-specific alternative and claims no reject for it anywhere.
          {canApprove ? '' : ' Approve stays with the CLI.'}
        </p>
      </Card>
    );
  }
  const application = standing.kind === 'application' ? detail.scope.application : null;
  const credential = standing.kind === 'sourcecredential' ? detail.scope.sourceCredential : null;
  const title =
    standing.kind === 'application'
      ? 'Reject is refused for application scope — what to do instead'
      : 'Reject is refused for SourceCredential scope — what to do instead';
  return (
    <AlertCallout tone="info" title={title}>
      {standing.kind === 'application' ? (
        <p>
          This plan waits for a decision, and an application-scope plan cannot be rejected — not
          from this page and not from the CLI: the admission webhook refuses the rejected phase on
          every path (ADR 0027). The alternative happens in the application repo
          {application?.name !== null && application?.name !== undefined && (
            <>
              {' '}
              of <code>{application.name}</code>
              {application.namespace !== null && (
                <>
                  {' '}
                  in <code>{application.namespace}</code>
                </>
              )}
            </>
          )}
          : revert the reviewed change there, and the Application reconciler supersedes this plan.
        </p>
      ) : (
        <p>
          This plan waits for a decision and cannot be rejected — and it is not an application plan,
          so the alternative is not a Git revert: re-widen the SourceCredential&apos;s coverage in
          its spec
          {credential?.name !== null && credential?.name !== undefined && (
            <>
              {' '}
              of <code>{credential.name}</code>
              {credential.namespace !== null && (
                <>
                  {' '}
                  in <code>{credential.namespace}</code>
                </>
              )}
            </>
          )}
          , and the SourceCredential reconciler supersedes this plan (ADR 0039).
          {canApprove ? '' : ' Approving it stays with the CLI.'}
        </p>
      )}
      <p style={{ color: 'var(--fg-faint)', fontSize: 12 }}>
        The admission webhook&apos;s rule, verbatim — guidance for you, not an answer this page
        received; nothing was sent and nothing wrote:
      </p>
      <blockquote
        style={{
          margin: '4px 0 0',
          padding: '6px 12px',
          borderLeft: '2px solid var(--border-strong)',
          fontSize: 13,
        }}
      >
        {standing.kind === 'application' ? APPLICATION_REJECT_RULE : SOURCECREDENTIAL_REJECT_RULE}
      </blockquote>
    </AlertCallout>
  );
}

function readNoteWords(
  standing: RejectStanding,
  canApprove: boolean,
  canReject: boolean,
): ReactNode {
  if (canApprove || canReject) {
    if (standing.kind === 'platform') {
      return canReject
        ? 'Pending platform plans can be approved or rejected here with an OS confirmation (webhook writer rules and RBAC still apply).'
        : 'Pending platform plans can be approved here with an OS confirmation; reject stays with the CLI (`apprafter migration reject …`).';
    }
    if (standing.kind === 'application') {
      return 'Pending plans can be approved here with an OS confirmation; an application-scope plan cannot be rejected anywhere — its rule above says what to do instead.';
    }
    if (standing.kind === 'sourcecredential') {
      return 'Pending plans can be approved here with an OS confirmation; a SourceCredential-scope plan is approve-only, and reject is refused everywhere.';
    }
    if (standing.kind === 'unnamed') {
      return 'Pending plans can be approved here with an OS confirmation; whether reject could exist depends on the scope this plan does not name.';
    }
    return `This plan’s phase is decided (${standing.phase}), so no pending approval or rejection decision is open.`;
  }
  if (standing.kind === 'platform') {
    return (
      <>
        This page reads only. Approve and reject stay with the CLI (`apprafter migration …`);
        nothing here writes.
      </>
    );
  }
  if (standing.kind === 'application') {
    return (
      <>
        This page reads only. Approve stays with the CLI (`apprafter migration approve …`); an
        application-scope plan cannot be rejected anywhere — its rule above says what to do instead.
        Nothing here writes.
      </>
    );
  }
  if (standing.kind === 'sourcecredential') {
    return (
      <>
        This page reads only. Approve stays with the CLI (`apprafter migration approve …`); a
        SourceCredential-scope plan is approve-only, and reject is refused everywhere. Nothing here
        writes.
      </>
    );
  }
  if (standing.kind === 'unnamed') {
    return (
      <>
        This page reads only. Approve stays with the CLI (`apprafter migration …`); whether reject
        could exist depends on the scope this plan does not name, so nothing here offers one.
        Nothing here writes.
      </>
    );
  }
  return (
    <>
      This page reads only. Approve stays with the CLI (`apprafter migration …`); this plan&apos;s
      phase is decided, so no rejection decision is open. Nothing here writes.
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
        {...(props.embedded !== true && {
          actions: <Button onClick={props.onBack}>Back to the list</Button>,
        })}
      />
    );
  }
  return (
    <PlanBody
      detail={value.report.detail}
      canApprove={props.onApprove !== undefined}
      canReject={props.onReject !== undefined}
    />
  );
}

export function PlanDetailScreen(props: PlanDetailScreenProps): ReactNode {
  const {
    liveControl,
    embedded = false,
    onApprove,
    approveDisabled = false,
    onReject,
    rejectDisabled = false,
    read,
  } = props;
  const interactive = onApprove !== undefined || onReject !== undefined;
  const foundDetail =
    read.status === 'ready' &&
    read.value.reach.status === 'reached' &&
    read.value.report !== null &&
    read.value.report.plan === 'found'
      ? read.value.report.detail
      : null;
  const approveButton =
    onApprove !== undefined && foundDetail !== null && isAwaitingDecision(foundDetail.phase) ? (
      <Button variant="primary" disabled={approveDisabled} onClick={() => onApprove(foundDetail)}>
        Approve…
      </Button>
    ) : null;
  const rejectButton =
    onReject !== undefined &&
    foundDetail !== null &&
    isAwaitingDecision(foundDetail.phase) &&
    foundDetail.scope.scopeType === 'platform' ? (
      <Button variant="danger" disabled={rejectDisabled} onClick={() => onReject(foundDetail)}>
        Reject…
      </Button>
    ) : null;
  if (embedded) {
    return (
      <div className="approvals-detail-pane">
        <div className="approvals-detail-head">
          <div>
            <h2 className="approvals-detail-title">{`${props.namespace}/${props.name}`}</h2>
            <p className="page-sub" style={{ margin: '2px 0 0' }}>
              {interactive
                ? `MigrationPlan details on ${props.target}.`
                : `MigrationPlan details on ${props.target} — read only.`}
            </p>
          </div>
          <div style={{ display: 'flex', alignItems: 'center', gap: 8, flexWrap: 'wrap' }}>
            {approveButton}
            {rejectButton}
            {liveControl}
          </div>
        </div>
        <Body {...props} />
      </div>
    );
  }
  return (
    <div className="page">
      <PageHeader
        title={`${props.namespace}/${props.name}`}
        size={22}
        sub={
          interactive
            ? `The MigrationPlan's own facts, as ${props.target}'s cluster carries them.`
            : `The MigrationPlan's own facts, as ${props.target}'s cluster carries them — read only.`
        }
        actions={
          <>
            <Button variant="ghost" onClick={props.onBack}>
              Back to the list
            </Button>
            {approveButton}
            {rejectButton}
            {liveControl}
          </>
        }
      />
      <Body {...props} />
    </div>
  );
}
