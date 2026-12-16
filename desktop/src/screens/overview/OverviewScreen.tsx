// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Overview page (WI-672): a Core-backed summary of one target's status read, with the
// node and resource read beside it. The primary status read gates everything (B78): a pending
// read is the reading panel, a rejected read is the fence or the couldn't-read panel, and a
// non-reached cluster is its access state with no fact cards under it — the secondary read
// included, whatever partial report it may carry. A reached read that answers no report is a
// neutral gap, never a healthy one. Every visible fact is the report's own: the health
// verdict, the counts and the upgrade line are Core's summary carried unchanged, each
// section refuses locally with its own structured detail, and the two successful top
// absences stay distinct. Pending or unknown approvals lead the page as a warn banner
// before the summary cards (WI-964); the page's only action is the host-injected node
// navigation (a node name opens the Nodes section with exactly that node) — absent
// callbacks leave plain text and no invented action, and generic section navigation is
// the Shell sidebar's alone, so the page invents no route of its own. The page owns no
// clock (ages come from the `now` prop), no query,
// no effect and no transport; its one local state is expanding the capped attention list,
// which makes no call. The optional `liveControl` is a header slot the host injects; its
// absence invents no Live state.
import type { MouseEvent, ReactNode } from 'react';
import { useState } from 'react';
import { BucketBars } from '../../components/BucketBars';
import { Button } from '../../components/Button';
import { Card } from '../../components/Card';
import { SpinnerGapIcon } from '../../components/icons';
import { PageHeader } from '../../components/PageHeader';
import { formatBytes, formatCpu } from '../../components/resourceQuantity';
import { StatePanel } from '../../components/StatePanel';
import { StatusPill } from '../../components/StatusPill';
import type { Tone } from '../../components/tone';
import type { AppRegistration } from '../../ipc/generated/AppRegistration';
import type { AppRollup } from '../../ipc/generated/AppRollup';
import type { BackupHealth } from '../../ipc/generated/BackupHealth';
import type { BackupsView } from '../../ipc/generated/BackupsView';
import type { ConditionView } from '../../ipc/generated/ConditionView';
import type { Health } from '../../ipc/generated/Health';
import type { Line } from '../../ipc/generated/Line';
import type { LiveRead } from '../../ipc/generated/LiveRead';
import type { NoClusterWhy } from '../../ipc/generated/NoClusterWhy';
import type { NodeReport } from '../../ipc/generated/NodeReport';
import type { PendingPlan } from '../../ipc/generated/PendingPlan';
import type { PendingPlans } from '../../ipc/generated/PendingPlans';
import type { PinnedApp } from '../../ipc/generated/PinnedApp';
import type { PlatformStackView } from '../../ipc/generated/PlatformStackView';
import type { ProblemApp } from '../../ipc/generated/ProblemApp';
import type { RetentionFacts } from '../../ipc/generated/RetentionFacts';
import type { Section } from '../../ipc/generated/Section';
import type { StatusReport } from '../../ipc/generated/StatusReport';
import type { StatusSummary } from '../../ipc/generated/StatusSummary';
import type { TopRead } from '../../ipc/generated/TopRead';
import type { TopReport } from '../../ipc/generated/TopReport';
import type { UiError } from '../../ipc/generated/UiError';
import { relativeAge } from '../../state/ages';
import { type AccessActions, AccessState, ReadErrorState } from '../access/AccessState';

export interface OverviewScreenProps {
  /** The read target's name, for the access panels' titles. */
  readonly target: string;
  /** The clock this page ages instants against — the host's, never an ambient one. */
  readonly now: number;
  /** The last contact that succeeded before this read: `null` is never shown as 0. */
  readonly lastContact: number | null;
  readonly actions: AccessActions;
  /**
   * The one status read, already made: the page's primary gate. Local presentation state
   * only — not a new IPC envelope or contract.
   */
  readonly statusRead:
    | { readonly status: 'pending' }
    | { readonly status: 'error'; readonly error: UiError }
    | { readonly status: 'ready'; readonly value: LiveRead<StatusReport> };
  /**
   * The node and resource read beside it: a secondary whose failures localize into the
   * Resources and Nodes cards only, never the page's access.
   */
  readonly topRead:
    | { readonly status: 'pending' }
    | { readonly status: 'error'; readonly error: UiError }
    | { readonly status: 'ready'; readonly value: LiveRead<TopRead> };
  /**
   * The target's machine type from the injected configuration; `null` is Unknown and is
   * never guessed from a node's capacity.
   */
  readonly machineSku: string | null;
  /**
   * Opening one node by name from this page's Nodes table: the host's controlled navigation
   * to the Nodes section of the same target tab. Absent (an unhooked pure preview), the node
   * names stay plain text and no action is invented — the screen itself starts no query and
   * no operation either way.
   */
  readonly onOpenNode?: (name: string) => void;
  /** A header action slot the host injects; absent, it invents no Live state. */
  readonly liveControl?: ReactNode;
}

const UNKNOWN = 'Unknown';
const NOT_REPORTED = 'Not reported';

/** The attention list's first page; Show all is the page's one local state. */
const ATTENTION_INITIAL = 10;

/** The health verdict's own words, mapped one-to-one; nothing is re-derived. */
const HEALTH_TEXT: Record<Health, string> = {
  unknown: 'Unknown',
  ok: 'OK',
  attention: 'Attention',
  failing: 'FAILING',
};

const HEALTH_TONE: Record<Health, Tone> = {
  unknown: 'neutral',
  ok: 'ok',
  attention: 'warn',
  failing: 'err',
};

/** The structured detail some carries, else its message; a payload is never parsed. */
function detailOf(error: UiError): string {
  const detail = error.fields.detail;
  return typeof detail === 'string' && detail.length > 0 ? detail : error.message;
}

/** A null metadata field is the word Unknown, never an empty cell that reads as a zero. */
function metaText(value: string | null): string {
  return value === null ? UNKNOWN : value;
}

/** A raw instant stays visible, with its age against the given clock; parsing is display only. */
function instantCell(raw: string | null, now: number): ReactNode {
  if (raw === null) return UNKNOWN;
  return `${raw} · ${relativeAge(Date.parse(raw), now)}`;
}

/** What True means for a condition, serialized — a label, never a green/red verdict. */
function polarityText(polarity: ConditionView['polarity']): string {
  switch (polarity) {
    case 'positive':
      return 'Positive';
    case 'negative':
      return 'Negative';
    case 'reported_elsewhere':
      return 'Reported elsewhere';
    case null:
      return 'Unknown';
    default: {
      // Exhaustive over the generated union: a new polarity fails to compile, never quietly
      // renders as a healthy one.
      const rest: never = polarity;
      return rest;
    }
  }
}

/** The two no-cluster whys stay apart, as words the secondary's own cards may show. */
function whyWords(why: NoClusterWhy): string {
  switch (why) {
    case 'not_provisioned':
      return 'no server is provisioned for this target';
    case 'not_cached':
      return 'no kubeconfig is cached on this computer';
    default: {
      // Exhaustive over the generated union: an unknown why fails to compile instead of
      // quietly reading as one of the known ones.
      const rest: never = why;
      return rest;
    }
  }
}

/** The secondary read, classified once for the two cards that may show it. */
type TopView =
  | { readonly kind: 'pending' }
  | { readonly kind: 'rejected'; readonly reason: string }
  | { readonly kind: 'unreached'; readonly reason: string }
  | { readonly kind: 'no_report' }
  | { readonly kind: 'no_nodes' }
  | { readonly kind: 'no_node_list' }
  | { readonly kind: 'report'; readonly report: TopReport };

function topViewOf(top: OverviewScreenProps['topRead']): TopView {
  if (top.status === 'pending') return { kind: 'pending' };
  if (top.status === 'error') return { kind: 'rejected', reason: detailOf(top.error) };
  if (top.value.reach.status !== 'reached') {
    const reach = top.value.reach;
    let reason: string;
    if (reach.status === 'no_cluster') {
      reason = `no cluster: ${whyWords(reach.why)}`;
    } else if (reach.status === 'not_bootstrapped') {
      reason = 'bootstrap is not finished';
    } else {
      reason = detailOf(reach.error);
    }
    return { kind: 'unreached', reason };
  }
  const read = top.value.report;
  if (read === null) return { kind: 'no_report' };
  if (read.status === 'no_nodes') return { kind: 'no_nodes' };
  if (read.status === 'no_node_list') return { kind: 'no_node_list' };
  return { kind: 'report', report: read.report };
}

/** One honest local line: a section's own state, in its card, outside any table scroll. */
function LocalState({ children }: { children: ReactNode }) {
  return <p className="overview-local-state">{children}</p>;
}

/** The secondary's own words, inside its two cards — never the page's access. */
function topText(view: TopView): string | null {
  switch (view.kind) {
    case 'pending':
      return 'Reading the node and resource read…';
    case 'rejected':
      return `The node and resource read was rejected — ${view.reason}`;
    case 'unreached':
      return `The node and resource read did not reach the cluster — ${view.reason}`;
    case 'no_report':
      return 'The node and resource read answered no report';
    case 'no_nodes':
      return 'No nodes in this cluster';
    case 'no_node_list':
      return 'No node list in this read';
    case 'report':
      return null;
    default: {
      // Exhaustive over the local view union: a new kind fails to compile.
      const rest: never = view;
      return rest;
    }
  }
}

function TopLocal({ view }: { view: TopView }): ReactNode {
  const text = topText(view);
  if (text === null) return null;
  return <LocalState>{text}</LocalState>;
}

function HealthCard({ health, nodeDiskPressure }: { health: Health; nodeDiskPressure: boolean }) {
  return (
    <Card title="Health">
      <div className="overview-health">
        <StatusPill tone={HEALTH_TONE[health]} dot>
          {HEALTH_TEXT[health]}
        </StatusPill>
        <span className="overview-health-note">The read’s own verdict, carried unchanged</span>
        {nodeDiskPressure && <span className="overview-kpi-warn">Node disk pressure reported</span>}
      </div>
    </Card>
  );
}

/**
 * The approvals banner (WI-964): pending plans and unknown or refused approval states are the
 * page's first read, ahead of every summary card — before a potentially long list of raw
 * conditions. The words are the report's own: a pending state lists Core's plans with their
 * raw facts, a refusal keeps its source detail, and a known zero answers null and stays the
 * quiet Approvals card. The banner offers no action: a decision belongs to a later leaf,
 * never a fake approval or a Review shortcut.
 */
function ApprovalsBanner({ plans, now }: { plans: Section<PendingPlans>; now: number }) {
  if (plans.status === 'not_read') {
    return (
      <section className="overview-banner" data-tone="warn" aria-label="Approval state unknown">
        <div className="overview-banner-head">
          <StatusPill tone="warn" dot>
            Unknown
          </StatusPill>
          <h2 className="overview-banner-title">Approval state is unknown</h2>
        </div>
        <p className="overview-banner-line">{`The plans were not read — ${detailOf(plans.error)}`}</p>
      </section>
    );
  }
  if (plans.status === 'not_checked') {
    return (
      <section className="overview-banner" data-tone="warn" aria-label="Approval state unknown">
        <div className="overview-banner-head">
          <StatusPill tone="warn" dot>
            Unknown
          </StatusPill>
          <h2 className="overview-banner-title">Approval state is unknown</h2>
        </div>
        <p className="overview-banner-line">The plans were not checked in this read</p>
      </section>
    );
  }
  const waiting = plans.value.plans;
  if (waiting.length === 0) {
    // Known zero: the plans were read and none are waiting — quiet, the card alone.
    return null;
  }
  return (
    <section className="overview-banner" data-tone="warn" aria-label="Approvals waiting">
      <div className="overview-banner-head">
        <StatusPill tone="warn" dot>
          Waiting
        </StatusPill>
        <h2 className="overview-banner-title">
          {`${
            waiting.length === 1 ? '1 plan is' : `${waiting.length} plans are`
          } waiting for a decision`}
        </h2>
      </div>
      <ol className="overview-plans">
        {waiting.map((plan: PendingPlan) => (
          <li
            key={`${plan.namespace ?? UNKNOWN}/${plan.name ?? UNKNOWN}`}
            className="overview-plan"
          >
            <span className="overview-plan-name">
              {`${metaText(plan.namespace)}/${metaText(plan.name)}`}
            </span>
            <span className="overview-plan-facts">
              {`classification ${plan.classification ?? UNKNOWN}`}
            </span>
            <span className="overview-plan-facts">{instantCell(plan.created, now)}</span>
          </li>
        ))}
      </ol>
    </section>
  );
}

function ApprovalsCard({
  plans,
  approvals,
}: {
  plans: Section<PendingPlans>;
  approvals: number | null;
}) {
  if (plans.status === 'not_read') {
    return (
      <Card title="Approvals" note="?">
        <LocalState>{`Approval state unknown — ${detailOf(plans.error)}`}</LocalState>
      </Card>
    );
  }
  if (plans.status === 'not_checked') {
    return (
      <Card title="Approvals" note="?">
        <LocalState>Approval state unknown — the plans were not checked in this read</LocalState>
      </Card>
    );
  }
  const waiting = plans.value.plans;
  const note = approvals === null ? '?' : String(approvals);
  return (
    <Card title="Approvals" note={note}>
      <div className="overview-kpi-body">
        <span className="overview-kpi-value" data-tone={waiting.length > 0 ? 'warn' : undefined}>
          {note}
        </span>
        <span className="overview-kpi-meta">
          {waiting.length === 0
            ? 'No plans are waiting for a decision'
            : `${approvals ?? '?'} waiting for a decision`}
        </span>
      </div>
    </Card>
  );
}

function PlatformCard({
  platform,
  summary,
}: {
  platform: Section<PlatformStackView | null>;
  summary: StatusSummary;
}) {
  // The facts stay the report's own in every branch; the card invents no action — the
  // Platform page is reached through the Shell sidebar like every other section.
  let body: ReactNode;
  if (platform.status === 'not_read') {
    body = (
      <LocalState>{`The platform stack was not read — ${detailOf(platform.error)}`}</LocalState>
    );
  } else if (platform.status === 'not_checked') {
    body = <LocalState>The platform stack was not checked in this read</LocalState>;
  } else {
    const stack = platform.value;
    if (stack === null) {
      body = <LocalState>No platform stack in this read: nothing is inferred here</LocalState>;
    } else {
      const current = stack.versions.current ?? NOT_REPORTED;
      const target = stack.versions.target ?? NOT_REPORTED;
      body = (
        <div className="overview-kpi-body">
          <span className="overview-kpi-value" title={current}>
            {current}
          </span>
          <div className="overview-kpi-meta">
            <span className="overview-kpi-line">
              <span>Current version</span>
              <span>{current}</span>
            </span>
            <span className="overview-kpi-line">
              <span>Target version</span>
              <span>{target}</span>
            </span>
            {summary.upgradeAvailable !== null && (
              <span className="overview-kpi-line">
                <span className="overview-kpi-accent">Upgrade available (reported)</span>
                <span className="overview-kpi-accent">{summary.upgradeAvailable}</span>
              </span>
            )}
          </div>
        </div>
      );
    }
  }
  return <Card title="Platform">{body}</Card>;
}

/** The backup verdict's own compact KPI body; failing is the one verdict that carries an error tone. */
function healthBody(health: BackupHealth, now: number): ReactNode {
  switch (health.status) {
    case 'working': {
      const age =
        health.lastSuccess === null ? UNKNOWN : relativeAge(Date.parse(health.lastSuccess), now);
      return (
        <div className="overview-kpi-body">
          <span className="overview-kpi-value">Working</span>
          <div className="overview-kpi-meta">
            <span className="overview-kpi-line">
              <span>Last success</span>
              <span title={health.lastSuccess ?? undefined}>{age}</span>
            </span>
          </div>
        </div>
      );
    }
    case 'failing': {
      const sinceAge = health.since === null ? UNKNOWN : relativeAge(Date.parse(health.since), now);
      return (
        <div className="overview-kpi-body">
          <StatusPill tone="err" dot>
            Failing
          </StatusPill>
          <div className="overview-kpi-meta">
            <span className="overview-kpi-line">
              <span>Reason</span>
              <span title={health.reason}>{health.reason}</span>
            </span>
            <span className="overview-kpi-line">
              <span>Since</span>
              <span title={health.since ?? undefined}>{sinceAge}</span>
            </span>
          </div>
        </div>
      );
    }
    case 'not_known':
      return (
        <div className="overview-kpi-body">
          <span className="overview-kpi-value">Not known</span>
          <div className="overview-kpi-meta">
            <span className="overview-kpi-line">
              <span>Reason</span>
              <span title={health.reason}>{health.reason}</span>
            </span>
          </div>
        </div>
      );
    case 'not_reported':
      return (
        <div className="overview-kpi-body">
          <span className="overview-kpi-value">Not reported</span>
          <div className="overview-kpi-meta">
            {health.predates !== null && (
              <span>{`Operator without backup reporting: ${health.predates}`}</span>
            )}
            {health.staleLeft && <span>Conditions left by a newer release: Yes</span>}
          </div>
        </div>
      );
    default: {
      // Exhaustive over the generated union: a new verdict fails to compile, never quietly
      // renders as a working one.
      const rest: never = health;
      return rest;
    }
  }
}

function RetentionWarning({ retention, now }: { retention: RetentionFacts; now: number }) {
  const condition = retention.condition;
  return (
    <div className="overview-attention-note">
      <span className="overview-attention-title">Retention needs attention</span>
      <span>
        {`${condition.type} · ${condition.status} · ${condition.reason} — ${condition.message}`}
      </span>
      <span className="overview-attention-line">
        <span>Last prune</span>
        <span>
          {retention.lastPrune === null ? NOT_REPORTED : instantCell(retention.lastPrune, now)}
        </span>
      </span>
    </div>
  );
}

function BackupsCard({
  backups,
  platform,
  now,
}: {
  backups: BackupsView | null;
  platform: Section<PlatformStackView | null>;
  now: number;
}) {
  if (backups === null) {
    // A null view is unknown: the platform's absence or refusal reason where one exists.
    const reason = platform.status === 'not_read' ? ` — ${detailOf(platform.error)}` : '';
    return (
      <Card title="Backups">
        <LocalState>{`Backup state unknown${reason}`}</LocalState>
      </Card>
    );
  }
  if (!backups.enabled) {
    return (
      <Card title="Backups">
        <LocalState>Not enabled</LocalState>
      </Card>
    );
  }
  if (backups.health === null) {
    // Enabled with no verdict is an honest gap, never a working backup.
    return (
      <Card title="Backups">
        <LocalState>Backup state unknown</LocalState>
      </Card>
    );
  }
  return (
    <Card title="Backups">
      {healthBody(backups.health, now)}
      {backups.retention?.attention && <RetentionWarning retention={backups.retention} now={now} />}
    </Card>
  );
}

function isConditionAnomalous(condition: ConditionView): boolean {
  if (condition.polarity === 'positive') return condition.status !== 'True';
  if (condition.polarity === 'negative') return condition.status === 'True';
  return false;
}

function ConditionsCard({
  platform,
  now,
}: {
  platform: Section<PlatformStackView | null>;
  now: number;
}) {
  if (platform.status === 'not_read') {
    return (
      <Card title="Reported conditions">
        <LocalState>
          {`The reported conditions were not read — ${detailOf(platform.error)}`}
        </LocalState>
      </Card>
    );
  }
  if (platform.status === 'not_checked') {
    return (
      <Card title="Reported conditions">
        <LocalState>The reported conditions were not checked in this read</LocalState>
      </Card>
    );
  }
  const stack = platform.value;
  if (stack === null) {
    return (
      <Card title="Reported conditions">
        <LocalState>No platform stack in this read: no conditions are reported here</LocalState>
      </Card>
    );
  }
  const hasAnomalous = stack.conditions.some(isConditionAnomalous);
  return (
    <Card
      title="Reported conditions"
      note={`${stack.conditions.length} ${stack.conditions.length === 1 ? 'condition' : 'conditions'}`}
    >
      <details className="overview-conditions-details" open={hasAnomalous}>
        <summary className="overview-conditions-summary">
          <span className="overview-conditions-chips">
            {stack.conditions.map((condition: ConditionView) => (
              <span
                key={condition.type}
                className="overview-condition-chip"
                data-anomalous={isConditionAnomalous(condition) || undefined}
                title={`${condition.reason}: ${condition.message}`}
              >
                {`${condition.type}: ${condition.status}`}
              </span>
            ))}
          </span>
          <span className="overview-conditions-toggle-hint">Details</span>
        </summary>
        <div className="overview-conditions-body">
          <div className="data-table-scroll">
            <table className="data-table overview-table" aria-label="Reported conditions">
              <colgroup>
                <col style={{ width: '170px' }} />
                <col style={{ width: '74px' }} />
                <col style={{ width: '140px' }} />
                <col />
                <col style={{ width: '130px' }} />
                <col style={{ width: '175px' }} />
              </colgroup>
              <thead>
                <tr>
                  <th scope="col">Condition</th>
                  <th scope="col">Status</th>
                  <th scope="col">Reason</th>
                  <th scope="col">Message</th>
                  <th scope="col">Meaning</th>
                  <th scope="col">Last transition</th>
                </tr>
              </thead>
              <tbody>
                {stack.conditions.map((condition: ConditionView) => {
                  const transitionText = instantCell(condition.lastTransition, now);
                  return (
                    <tr key={condition.type}>
                      <td title={condition.type}>
                        {condition.type}
                        {condition.notCurrent && (
                          <span className="overview-not-current">Not current</span>
                        )}
                      </td>
                      <td>{condition.status}</td>
                      <td title={condition.reason}>{condition.reason}</td>
                      <td title={condition.message}>{condition.message}</td>
                      <td>{polarityText(condition.polarity)}</td>
                      <td title={condition.lastTransition ?? undefined}>{transitionText}</td>
                    </tr>
                  );
                })}
              </tbody>
            </table>
          </div>
        </div>
      </details>
    </Card>
  );
}

function RegistrationFacts({
  registration,
  namingFailed,
}: {
  registration: AppRegistration | null;
  namingFailed: boolean;
}) {
  if (registration === null) {
    if (namingFailed) {
      // Core could not read the registrations: the claim is unknown, never unclaimed.
      return (
        <span className="overview-row-facts">Registration unknown — names could not be read</span>
      );
    }
    return <span className="overview-row-facts">Unclaimed application</span>;
  }
  return (
    <span className="overview-row-facts">
      {`${metaText(registration.application)} · ${metaText(registration.environment)}`}
    </span>
  );
}

function ProblemRow({
  problem,
  namingFailed,
  now,
}: {
  problem: ProblemApp;
  namingFailed: boolean;
  now: number;
}) {
  const heldLine =
    problem.held === null
      ? null
      : `Held: ${problem.held.reason} — ${problem.held.message}${
          problem.held.since !== null ? ` — since ${problem.held.since}` : ''
        }`;
  const newestLine =
    problem.newest === null
      ? null
      : `Newest: ${problem.newest.reason} — ${problem.newest.message} (${problem.newest.count} sightings, last seen `;
  return (
    <li className="overview-attention-item">
      <div className="overview-attention-top">
        <span className="overview-row-name">
          {`${metaText(problem.namespace)}/${metaText(problem.name)}`}
        </span>
        <span className="overview-row-facts">{`Ledger entries: ${problem.ledgerCount}`}</span>
      </div>
      <RegistrationFacts registration={problem.registration} namingFailed={namingFailed} />
      {(heldLine !== null || newestLine !== null) && (
        <div className="overview-attention-details">
          {heldLine !== null && (
            <span className="overview-row-facts" title={heldLine}>
              {heldLine}
            </span>
          )}
          {newestLine !== null && problem.newest !== null && (
            <span className="overview-row-facts" title={`${newestLine}${problem.newest.lastSeen})`}>
              {newestLine}
              {instantCell(problem.newest.lastSeen, now)})
            </span>
          )}
        </div>
      )}
    </li>
  );
}

function AttentionList({
  problems,
  namingFailed,
  now,
}: {
  problems: Array<ProblemApp>;
  namingFailed: boolean;
  now: number;
}) {
  // The page's one local state: showing the rest of Core's list is pure client UI — no call,
  // no refetch, no callback.
  const [expanded, setExpanded] = useState(false);
  const expand = () => setExpanded(true);
  const shown = expanded ? problems : problems.slice(0, ATTENTION_INITIAL);
  const hidden = problems.length - shown.length;
  return (
    <div className="overview-attention">
      <h3 className="overview-subhead">Needs attention</h3>
      <ul className="overview-rows" aria-label="Needs attention">
        {shown.map((problem: ProblemApp) => (
          <ProblemRow
            key={`${problem.namespace ?? UNKNOWN}/${problem.name ?? UNKNOWN}`}
            problem={problem}
            namingFailed={namingFailed}
            now={now}
          />
        ))}
      </ul>
      {hidden > 0 && <p className="overview-more">… and {hidden} more</p>}
      {hidden > 0 && <Button onClick={expand}>Show all {problems.length}</Button>}
    </div>
  );
}

function PinnedList({ pinned }: { pinned: Array<PinnedApp> }) {
  return (
    <div className="overview-pinned">
      <h3 className="overview-subhead">{`Pinned to a digest (${pinned.length})`}</h3>
      {pinned.length === 0 ? (
        <LocalState>No applications are held at a digest</LocalState>
      ) : (
        <ul className="overview-rows" aria-label="Pinned to a digest">
          {pinned.map((entry: PinnedApp) => {
            const label = `${metaText(entry.namespace)}/${metaText(entry.name)}`;
            return (
              <li key={`${label}/${entry.reference}`} className="overview-pinned-row">
                <span className="overview-row-name">{label}</span>
                <span className="overview-pinned-ref" title={entry.reference}>
                  {entry.reference}
                </span>
              </li>
            );
          })}
        </ul>
      )}
    </div>
  );
}

function ApplicationsCard({
  apps,
  problemApps,
  now,
}: {
  apps: Section<AppRollup>;
  problemApps: number | null;
  now: number;
}) {
  if (apps.status === 'not_read') {
    return (
      <Card title="Applications" note="?">
        <LocalState>{`Application state unknown — ${detailOf(apps.error)}`}</LocalState>
      </Card>
    );
  }
  if (apps.status === 'not_checked') {
    return (
      <Card title="Applications" note="?">
        <LocalState>The applications were not checked in this read</LocalState>
      </Card>
    );
  }
  const rollup = apps.value;
  const probCount = problemApps ?? rollup.problems.length;
  const probShare =
    rollup.checked > 0 ? Math.min(100, Math.max(0, (probCount / rollup.checked) * 100)) : 0;
  const okShare = Math.max(0, 100 - probShare);
  return (
    <Card
      title="Applications"
      note={problemApps === null ? '?' : `${problemApps} reporting problems or held`}
    >
      <div className="overview-apps-summary">
        <div className="overview-apps-head">
          <span className="overview-apps-count">{String(rollup.checked)}</span>
          <span className="overview-row-facts">{`Checked · problem window: last ${rollup.windowHours} h`}</span>
        </div>
        {rollup.checked > 0 && (
          <div
            className="overview-health-bar"
            aria-hidden="true"
            title={`${rollup.checked} checked · ${probCount} reporting problems or held`}
          >
            {okShare > 0 && (
              <span className="overview-health-seg-ok" style={{ width: `${okShare}%` }} />
            )}
            {probShare > 0 && (
              <span className="overview-health-seg-prob" style={{ width: `${probShare}%` }} />
            )}
          </div>
        )}
      </div>
      {rollup.namingFailed && (
        <LocalState>Application registration names could not be read</LocalState>
      )}
      {rollup.problems.length === 0 ? (
        <LocalState>No applications report problems or are held</LocalState>
      ) : (
        <AttentionList problems={rollup.problems} namingFailed={rollup.namingFailed} now={now} />
      )}
      <PinnedList pinned={rollup.pinned} />
    </Card>
  );
}

/** Drawing geometry only: shares of the node's own capacity, clamped for the track, never for a value. */
const measuredShare = (line: Line): number =>
  line.capacity > 0 && line.inUse !== null
    ? Math.min(100, Math.max(0, (line.inUse / line.capacity) * 100))
    : 0;

const requestedShare = (line: Line): number =>
  line.capacity > 0 ? Math.min(100, Math.max(0, (line.requested / line.capacity) * 100)) : 0;

function isInteractiveRowTarget(target: EventTarget | null, row: HTMLElement): boolean {
  if (!(target instanceof Element)) return false;
  const interactive = target.closest(
    'button, a, input, select, textarea, summary, [role="button"], [role="link"]',
  );
  return interactive !== null && interactive !== row;
}

function hasTextSelection(): boolean {
  const selection = window.getSelection?.();
  return selection !== null && selection !== undefined && selection.toString().trim().length > 0;
}

function ResourceCell({ line, format }: { line: Line; format: (value: number | null) => string }) {
  const full = `capacity ${format(line.capacity)} · requested ${format(line.requested)} · in use ${format(line.inUse)}`;
  return (
    <div className="overview-resource" title={full}>
      <div className="overview-resource-geo" aria-hidden="true">
        {line.capacity > 0 && line.inUse !== null && (
          <span className="overview-resource-fill" style={{ width: `${measuredShare(line)}%` }} />
        )}
        {line.capacity > 0 && (
          <span className="overview-resource-tick" style={{ left: `${requestedShare(line)}%` }} />
        )}
      </div>
      <span className="overview-resource-nums">
        <span className="overview-resource-primary">
          {`${format(line.inUse)} / ${format(line.capacity)}`}
        </span>
        <span className="overview-resource-req">{` · req ${format(line.requested)}`}</span>
      </span>
    </div>
  );
}

function NodesTable({
  nodes,
  machineSku,
  cpuMemAbsent,
  diskAbsent,
  onOpenNode,
}: {
  nodes: Array<NodeReport>;
  machineSku: string | null;
  cpuMemAbsent: string | null;
  diskAbsent: string | null;
  onOpenNode: ((name: string) => void) | undefined;
}) {
  return (
    <>
      <div className="data-table-scroll">
        <table className="data-table overview-table overview-nodes-table" aria-label="Nodes">
          <colgroup>
            <col style={{ width: '150px' }} />
            <col style={{ width: '96px' }} />
            <col style={{ width: '132px' }} />
            <col />
            <col />
            <col />
          </colgroup>
          <thead>
            <tr>
              <th scope="col">Node</th>
              <th scope="col">Machine</th>
              <th scope="col">State</th>
              <th scope="col">CPU</th>
              <th scope="col">Memory</th>
              <th scope="col">Disk</th>
            </tr>
          </thead>
          <tbody>
            {nodes.map((node: NodeReport) => {
              const state = node.ready ? 'Ready' : 'NotReady';
              const stateLabel = node.cordoned ? `${state} · cordoned` : state;
              const onRowClick =
                onOpenNode === undefined
                  ? undefined
                  : (event: MouseEvent<HTMLTableRowElement>) => {
                      if (isInteractiveRowTarget(event.target, event.currentTarget)) return;
                      if (hasTextSelection()) return;
                      onOpenNode(node.name);
                    };
              return (
                <tr
                  key={node.name}
                  data-clickable={onOpenNode === undefined ? undefined : ''}
                  onClick={onRowClick}
                >
                  <td title={node.name}>
                    {onOpenNode === undefined ? (
                      node.name
                    ) : (
                      // The node's own name is the action's accessible name: choosing it asks
                      // the host to open that node in the Nodes section. The row's facts are
                      // never replaced or reclassified by the action.
                      <Button variant="ghost" size={26} onClick={() => onOpenNode(node.name)}>
                        {node.name}
                      </Button>
                    )}
                  </td>
                  <td title={machineSku ?? UNKNOWN}>{machineSku ?? UNKNOWN}</td>
                  <td title={stateLabel}>{stateLabel}</td>
                  <td>
                    <ResourceCell line={node.cpu} format={formatCpu} />
                  </td>
                  <td>
                    <ResourceCell line={node.memory} format={formatBytes} />
                  </td>
                  <td>
                    <ResourceCell line={node.disk} format={formatBytes} />
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      </div>
      {(cpuMemAbsent !== null || diskAbsent !== null) && (
        <div className="overview-node-notes">
          {cpuMemAbsent !== null && (
            <p className="overview-note">{`CPU and memory use unavailable: ${cpuMemAbsent}`}</p>
          )}
          {diskAbsent !== null && (
            <p className="overview-note">{`Disk use unavailable: ${diskAbsent}`}</p>
          )}
        </div>
      )}
    </>
  );
}

function ResourcesCard({ top }: { top: OverviewScreenProps['topRead'] }) {
  const view = topViewOf(top);
  return (
    <Card title="Resources">
      <TopLocal view={view} />
      {view.kind === 'report' && <BucketBars report={view.report} />}
    </Card>
  );
}

function NodesCard({
  top,
  machineSku,
  onOpenNode,
}: {
  top: OverviewScreenProps['topRead'];
  machineSku: string | null;
  onOpenNode: ((name: string) => void) | undefined;
}) {
  const view = topViewOf(top);
  return (
    <Card title="Nodes">
      <TopLocal view={view} />
      {view.kind === 'report' && (
        <NodesTable
          nodes={view.report.nodes}
          machineSku={machineSku}
          cpuMemAbsent={view.report.cpuMemAbsent}
          diskAbsent={view.report.diskAbsent}
          onOpenNode={onOpenNode}
        />
      )}
    </Card>
  );
}

function Facts({
  report,
  topRead,
  machineSku,
  now,
  onOpenNode,
}: {
  report: StatusReport;
  topRead: OverviewScreenProps['topRead'];
  machineSku: string | null;
  now: number;
  onOpenNode: ((name: string) => void) | undefined;
}) {
  return (
    <>
      {/* The approvals lead: pending plans or the unknown reason, before every summary card. */}
      <ApprovalsBanner plans={report.plans} now={now} />
      <div className="overview-grid">
        <div className="overview-kpi-strip">
          <HealthCard
            health={report.summary.health}
            nodeDiskPressure={report.summary.nodeDiskPressure}
          />
          <PlatformCard platform={report.platform} summary={report.summary} />
          <BackupsCard backups={report.backups} platform={report.platform} now={now} />
          <ApprovalsCard plans={report.plans} approvals={report.summary.approvals} />
        </div>
        <div className="overview-mid-split">
          <ResourcesCard top={topRead} />
          <ApplicationsCard apps={report.apps} problemApps={report.summary.problemApps} now={now} />
        </div>
        <div className="overview-wide">
          <NodesCard top={topRead} machineSku={machineSku} onOpenNode={onOpenNode} />
        </div>
        <div className="overview-wide">
          <ConditionsCard platform={report.platform} now={now} />
        </div>
      </div>
    </>
  );
}

function StatusBody({
  target,
  now,
  lastContact,
  actions,
  statusRead,
  topRead,
  machineSku,
  onOpenNode,
}: OverviewScreenProps) {
  if (statusRead.status === 'pending') {
    return <StatePanel icon={SpinnerGapIcon} spin title="Reading status…" />;
  }
  if (statusRead.status === 'error') {
    return (
      <ReadErrorState
        target={target}
        error={statusRead.error}
        lastContact={lastContact}
        now={now}
        actions={actions}
      />
    );
  }
  const { value } = statusRead;
  // The reach alone decides access (B78): a non-reached cluster hides every fact card, the
  // secondary read included, whatever partial report it may carry.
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
    // A reached read that answers no report is an honest gap, never a healthy one.
    return (
      <StatePanel
        tone="neutral"
        title="No status report in this read"
        text="The cluster was reached, but this read answered no status report: nothing is inferred here."
      />
    );
  }
  return (
    <Facts
      report={value.report}
      topRead={topRead}
      machineSku={machineSku}
      now={now}
      onOpenNode={onOpenNode}
    />
  );
}

export function OverviewScreen(props: OverviewScreenProps) {
  return (
    <div className="page">
      <PageHeader
        title="Overview"
        size={22}
        sub="What the cluster’s own status read reports, with the node and resource read beside it. Facts only: the counts and verdicts are the report’s own."
        actions={props.liveControl}
      />
      <StatusBody {...props} />
    </div>
  );
}
