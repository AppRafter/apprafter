// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Platform page (WI-671): a pure facts-only view of one platform read, in front of the
// access states (B78). Everything on it is a raw fact the read already carried — versions,
// pins, conditions, components, history — and the reach alone decides access: a pending read
// is the reading panel, a rejected read is the fence or the couldn't-read panel, and a
// non-reached cluster is its access state with no fact cards under it. No verdicts: an
// available version is only "reported", conditions carry their serialized polarity instead of
// green/red, and nothing here counts, filters or ages out anything. The page owns no clock
// (ages come from the `now` prop), no queries, no effects and no actions of its own — changes
// arrive in a later slice. The optional `liveControl` is a header slot the host injects; its
// absence invents no Live state. An empty Conditions, History or Components section says so in
// its own table — bare headers are never left for the operator to interpret — and Components
// keeps the stack's held overrides visible when versions were not reported, saying which is
// which.
import { type ReactNode, useState } from 'react';
import { Button } from '../../components/Button';
import { Card } from '../../components/Card';
import { SpinnerGapIcon } from '../../components/icons';
import { PageHeader } from '../../components/PageHeader';
import { CardRow } from '../../components/SettingRow';
import { StatePanel } from '../../components/StatePanel';
import { Tag } from '../../components/Tag';
import type { ConditionView } from '../../ipc/generated/ConditionView';
import type { HistoryEntry } from '../../ipc/generated/HistoryEntry';
import type { LiveRead } from '../../ipc/generated/LiveRead';
import type { PlatformDetail } from '../../ipc/generated/PlatformDetail';
import type { PlatformReport } from '../../ipc/generated/PlatformReport';
import type { UiError } from '../../ipc/generated/UiError';
import { relativeAge } from '../../state/ages';
import { formatLocalTimestamp } from '../../state/timestamps';
import { type AccessActions, AccessState, ReadErrorState } from '../access/AccessState';

export interface PlatformScreenProps {
  /** The read target's name, for the access panels' titles. */
  readonly target: string;
  /** The clock this page ages instants against — the host's, never an ambient one. */
  readonly now: number;
  /** The last contact that succeeded before this read: `null` is never shown as 0. */
  readonly lastContact: number | null;
  readonly actions: AccessActions;
  /**
   * The one platform read, already made: this page renders it and nothing else. Local
   * presentation state only — not a new IPC envelope or contract.
   */
  readonly read:
    | { readonly status: 'pending' }
    | { readonly status: 'error'; readonly error: UiError }
    | { readonly status: 'ready'; readonly value: LiveRead<PlatformReport> };
  /** A header action slot the host injects; absent, it invents no Live state. */
  readonly liveControl?: ReactNode;
  /** Optional interactive D.10 controls; when omitted, PlatformScreen stays strictly read-only. */
  readonly mutations?: PlatformMutationsProps | undefined;
}

export interface PlatformMutationsProps {
  readonly rechecking?: boolean | undefined;
  readonly banner?: ReactNode | undefined;
  readonly onCheckUpdates: () => void;
  readonly onOpenUpgrade: (options?: {
    readonly strategy?: 'channel' | 'pin' | undefined;
    readonly version?: string | undefined;
  }) => void;
  readonly onOpenRescue: () => void;
  readonly onOpenAutoscale: () => void;
  readonly onOpenEnv: () => void;
  readonly onOpenFreeze: (component: string, version?: string | null) => void;
  readonly onOpenUnfreeze: (component: string) => void;
}

const NOT_REPORTED = 'Not reported';

/** One explicit absence sentence inside a table's own columns — never bare headers. */
function EmptyRow({ span, text }: { span: number; text: string }) {
  return (
    <tr>
      <td colSpan={span} className="data-table-empty">
        {text}
      </td>
    </tr>
  );
}

/** A reported string, or its honest absence — never an empty cell that reads as a zero. */
function reported(value: string | null): string {
  return value === null ? NOT_REPORTED : value;
}

/** The stack's pin: what holds it, not whether that is right. */
function pinText(pin: string | null): string {
  return pin === null ? 'Unpinned' : `Frozen at ${pin}`;
}

/** Tri-state on purpose: the operator said on, said off, or said nothing (Unknown). */
function autoUpgradeText(autoUpgrade: boolean | null): string {
  if (autoUpgrade === null) return 'Unknown';
  return autoUpgrade ? 'On' : 'Off';
}

function tierText(tier: number | null): string {
  return tier === null ? 'Unknown' : String(tier);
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

/** Formats a raw instant in local time plus relative age against `now`, keeping local+UTC in `title`. */
function formatInstantWithAge(
  raw: string | null,
  now: number,
): { readonly display: string; readonly title: string | undefined } {
  if (raw === null) return { display: NOT_REPORTED, title: undefined };
  const ts = formatLocalTimestamp(raw);
  const epoch = ts?.epochMs ?? Date.parse(raw);
  const label = ts?.display ?? raw;
  return {
    display: `${label} · ${relativeAge(epoch, now)}`,
    title: ts?.title ?? raw,
  };
}

function VersionCard({
  stack,
  mutations,
}: {
  stack: PlatformDetail;
  mutations?: PlatformMutationsProps | undefined;
}) {
  const current = reported(stack.view.versions.current);
  const target = reported(stack.view.versions.target);
  const pinCandidate = stack.view.versions.available ?? stack.view.versions.current ?? undefined;
  return (
    <Card title="Version">
      <div className="platform-kpi-body">
        <span className="platform-kpi-value" title={current}>
          {current}
        </span>
        <span className="platform-kpi-sub">{`Target version: ${target}`}</span>
        <div className="platform-kpi-tags">
          <Tag variant="chip" mono>
            {pinText(stack.pin)}
          </Tag>
        </div>
        {mutations !== undefined && (
          <div style={{ display: 'flex', flexWrap: 'wrap', gap: 6, marginTop: 4 }}>
            {stack.pin === null ? (
              <Button
                size={26}
                onClick={() =>
                  mutations.onOpenUpgrade({
                    strategy: 'pin',
                    ...(pinCandidate !== undefined ? { version: pinCandidate } : {}),
                  })
                }
              >
                Pin version
              </Button>
            ) : (
              <>
                <Button
                  size={26}
                  onClick={() =>
                    mutations.onOpenUpgrade({
                      strategy: 'pin',
                      version: stack.pin ?? undefined,
                    })
                  }
                >
                  Change pin
                </Button>
                <Button
                  size={26}
                  variant="ghost"
                  onClick={() => mutations.onOpenUpgrade({ strategy: 'channel' })}
                >
                  Unpin
                </Button>
              </>
            )}
          </div>
        )}
      </div>
    </Card>
  );
}

function AvailabilityCard({ stack }: { stack: PlatformDetail }) {
  const available = reported(stack.view.versions.available);
  return (
    <Card title="Availability">
      <div className="platform-kpi-body">
        <span className="platform-kpi-value" title={available}>
          {available}
        </span>
        <span className="platform-kpi-sub">Available version (reported)</span>
      </div>
    </Card>
  );
}

function ConditionSummaryCard({ stack }: { stack: PlatformDetail }) {
  const total = stack.view.conditions.length;
  const notCurrent = stack.view.conditions.filter((c) => c.notCurrent).length;
  return (
    <Card title="Condition count">
      <div className="platform-kpi-body">
        <span className="platform-kpi-value">{String(total)}</span>
        <span className="platform-kpi-sub">
          {total === 1 ? 'condition reported' : 'conditions reported'}
        </span>
        {notCurrent > 0 && <span className="platform-kpi-sub">{`${notCurrent} not current`}</span>}
      </div>
    </Card>
  );
}

function UpstreamCheckCard({ stack, now }: { stack: PlatformDetail; now: number }) {
  const check = stack.view.versions.lastUpstreamCheck;
  const ts = formatLocalTimestamp(check);
  return (
    <Card title="Upstream check">
      <div className="platform-kpi-body">
        <span className="platform-kpi-value" title={ts?.title}>
          {check === null ? NOT_REPORTED : relativeAge(Date.parse(check), now)}
        </span>
        {ts !== null && (
          <span className="platform-kpi-sub" title={ts.title}>
            {ts.display}
          </span>
        )}
      </div>
    </Card>
  );
}

function DefaultsCard({
  stack,
  mutations,
}: {
  stack: PlatformDetail;
  mutations?: PlatformMutationsProps | undefined;
}) {
  return (
    <Card title="Defaults">
      <CardRow
        label="Autoscaling"
        value={stack.defaults.autoscale ?? 'Full (default)'}
        control={
          mutations !== undefined && (
            <Button size={26} onClick={mutations.onOpenAutoscale}>
              Change
            </Button>
          )
        }
      />
      <CardRow
        label="Default environment"
        value={stack.defaults.defaultEnvironment ?? 'Unset'}
        control={
          mutations !== undefined && (
            <Button size={26} onClick={mutations.onOpenEnv}>
              Change
            </Button>
          )
        }
      />
      <CardRow label="Channel" value={reported(stack.channel)} />
      <CardRow label="Auto-upgrade" value={autoUpgradeText(stack.autoUpgrade)} />
      <CardRow label="Tier" value={tierText(stack.tier)} />
    </Card>
  );
}

function ConditionsCard({ stack, now }: { stack: PlatformDetail; now: number }) {
  const conditions = stack.view.conditions;
  return (
    <Card title="Conditions" note="Not current: left on the stack by a newer release">
      {conditions.length === 0 ? (
        <p className="platform-empty">No conditions were carried in this report.</p>
      ) : (
        <ul className="platform-conditions-list" aria-label="Conditions">
          {conditions.map((condition: ConditionView) => {
            const transition = formatInstantWithAge(condition.lastTransition, now);
            return (
              <li key={condition.type} className="platform-condition-item">
                <div className="platform-condition-head">
                  <span className="platform-condition-type">
                    {condition.type}
                    {condition.notCurrent && (
                      <span className="platform-not-current">Not current</span>
                    )}
                  </span>
                  <Tag variant="chip" mono>
                    {condition.status}
                  </Tag>
                </div>
                <span className="platform-condition-reason" title={condition.reason}>
                  {condition.reason}
                </span>
                <p className="platform-condition-msg" title={condition.message}>
                  {condition.message}
                </p>
                <div className="platform-condition-meta">
                  <span>{polarityText(condition.polarity)}</span>
                  <span title={transition.title}>{transition.display}</span>
                </div>
              </li>
            );
          })}
        </ul>
      )}
    </Card>
  );
}

function ComponentsCard({
  stack,
  mutations,
}: {
  stack: PlatformDetail;
  mutations?: PlatformMutationsProps | undefined;
}) {
  const { rows, versionsReported } = stack.components;
  // Two honest absences stay apart: the operator named no versions, and where rows still
  // exist they are the stack's own held overrides — visible, never absorbed into a blank.
  const note = versionsReported
    ? undefined
    : rows.length === 0
      ? 'Not reported by the operator'
      : 'Versions were not reported by the operator; the rows below are the stack’s own overrides';
  const colSpan = mutations !== undefined ? 4 : 3;
  return (
    <Card title="Components" note={note}>
      {mutations !== undefined && (
        <div className="platform-card-toolbar">
          <Button size={26} onClick={() => mutations.onOpenFreeze('')}>
            Freeze component
          </Button>
        </div>
      )}
      <div className="data-table-scroll">
        <table className="data-table platform-table-compact" aria-label="Components">
          <colgroup>
            <col />
            <col style={{ width: '140px' }} />
            <col style={{ width: '170px' }} />
            {mutations !== undefined && <col style={{ width: '132px' }} />}
          </colgroup>
          <thead>
            <tr>
              <th scope="col">Component</th>
              <th scope="col">Version</th>
              <th scope="col">Frozen at</th>
              {mutations !== undefined && <th scope="col">Actions</th>}
            </tr>
          </thead>
          <tbody>
            {rows.length === 0 ? (
              <EmptyRow
                span={colSpan}
                text="No components were reported: the operator named no versions and no overrides are held."
              />
            ) : (
              rows.map((row) => {
                const version = reported(row.version);
                const pin = pinText(row.frozenAt);
                return (
                  <tr key={row.name}>
                    <td title={row.name}>{row.name}</td>
                    <td title={version}>{version}</td>
                    <td title={pin}>
                      {row.frozenAt === null ? (
                        pin
                      ) : (
                        <Tag variant="chip" mono>
                          {pin}
                        </Tag>
                      )}
                    </td>
                    {mutations !== undefined && (
                      <td className="platform-row-actions">
                        {row.frozenAt === null ? (
                          <Button
                            size={26}
                            onClick={() => mutations.onOpenFreeze(row.name, row.version)}
                          >
                            Freeze
                          </Button>
                        ) : (
                          <div style={{ display: 'inline-flex', gap: 6 }}>
                            <Button
                              size={26}
                              variant="ghost"
                              onClick={() => mutations.onOpenFreeze(row.name, row.frozenAt)}
                            >
                              Change pin
                            </Button>
                            <Button size={26} onClick={() => mutations.onOpenUnfreeze(row.name)}>
                              Unfreeze
                            </Button>
                          </div>
                        )}
                      </td>
                    )}
                  </tr>
                );
              })
            )}
          </tbody>
        </table>
      </div>
    </Card>
  );
}

function HistoryCard({
  stack,
  now,
  mutations,
}: {
  stack: PlatformDetail;
  now: number;
  mutations?: PlatformMutationsProps | undefined;
}) {
  const [showAll, setShowAll] = useState(false);
  // Presentation only: the first five of the stack's own order until expanded, never a re-sort.
  const shown = showAll ? stack.history : stack.history.slice(0, 5);
  const more = stack.history.length - shown.length;
  const colSpan = mutations !== undefined ? 4 : 3;
  return (
    <Card title="History">
      <div className="data-table-scroll">
        <table className="data-table platform-table-compact" aria-label="History">
          <colgroup>
            <col style={{ width: '110px' }} />
            <col />
            <col style={{ width: '116px' }} />
            {mutations !== undefined && <col style={{ width: '76px' }} />}
          </colgroup>
          <thead>
            <tr>
              <th scope="col">Version</th>
              <th scope="col">Applied</th>
              <th scope="col">Outcome</th>
              {mutations !== undefined && <th scope="col">Actions</th>}
            </tr>
          </thead>
          <tbody>
            {shown.length === 0 ? (
              // An empty history says so in the table's own columns: no entries were carried,
              // which bare headers would leave for the operator to guess at.
              <EmptyRow span={colSpan} text="No history was carried in this report." />
            ) : (
              shown.map((entry: HistoryEntry) => {
                const applied = formatInstantWithAge(entry.appliedAt, now);
                return (
                  <tr key={`${entry.version}-${entry.appliedAt ?? 'none'}`}>
                    <td title={entry.version}>{entry.version}</td>
                    <td title={applied.title}>{applied.display}</td>
                    <td title={entry.outcome}>
                      <Tag variant="chip" mono>
                        {entry.outcome}
                      </Tag>
                    </td>
                    {mutations !== undefined && (
                      <td className="platform-row-actions">
                        <Button
                          size={26}
                          variant="ghost"
                          onClick={() =>
                            mutations.onOpenUpgrade({ strategy: 'pin', version: entry.version })
                          }
                        >
                          Pin
                        </Button>
                      </td>
                    )}
                  </tr>
                );
              })
            )}
          </tbody>
        </table>
      </div>
      {(more > 0 || showAll) && (
        <div
          style={{
            display: 'flex',
            alignItems: 'center',
            justifyContent: 'space-between',
            gap: 8,
            marginTop: 6,
          }}
        >
          {more > 0 ? <p className="platform-more">… and {more} more</p> : <span />}
          {stack.history.length > 5 && (
            <Button size={26} variant="ghost" onClick={() => setShowAll((v) => !v)}>
              {showAll ? 'Show recent' : 'Show all'}
            </Button>
          )}
        </div>
      )}
    </Card>
  );
}

function Facts({
  stack,
  now,
  mutations,
}: {
  stack: PlatformDetail;
  now: number;
  mutations?: PlatformMutationsProps | undefined;
}) {
  return (
    <div className="platform-layout">
      <div className="platform-kpi-strip">
        <VersionCard stack={stack} mutations={mutations} />
        <AvailabilityCard stack={stack} />
        <ConditionSummaryCard stack={stack} />
        <UpstreamCheckCard stack={stack} now={now} />
      </div>
      <div className="platform-main-split">
        <div className="platform-main-col">
          <ComponentsCard stack={stack} mutations={mutations} />
          <HistoryCard stack={stack} now={now} mutations={mutations} />
        </div>
        <div className="platform-side-col">
          <DefaultsCard stack={stack} mutations={mutations} />
          <ConditionsCard stack={stack} now={now} />
        </div>
      </div>
    </div>
  );
}

function ReadBody({ target, now, lastContact, actions, read, mutations }: PlatformScreenProps) {
  if (read.status === 'pending') {
    return <StatePanel icon={SpinnerGapIcon} spin title="Reading platform…" />;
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
  // The reach alone decides access; no other input can override it (B78).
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
  if (value.report === null || value.report.stack === null) {
    // A reached read that answers no report is an honest gap, never a healthy one.
    return (
      <StatePanel
        tone="neutral"
        title="No platform report in this read"
        text="The cluster was reached, but this read answered no platform report: nothing is inferred here."
      />
    );
  }
  return <Facts stack={value.report.stack} now={now} mutations={mutations} />;
}

export function PlatformScreen(props: PlatformScreenProps) {
  const { mutations } = props;
  const headerActions =
    mutations === undefined ? (
      props.liveControl
    ) : (
      <div className="platform-header-actions">
        {props.liveControl}
        <Button size={28} onClick={mutations.onOpenRescue} variant="danger">
          Rescue
        </Button>
        <Button
          size={28}
          onClick={mutations.onCheckUpdates}
          pending={Boolean(mutations.rechecking)}
        >
          {mutations.rechecking ? 'Checking…' : 'Check updates'}
        </Button>
        <Button size={28} variant="primary" onClick={() => mutations.onOpenUpgrade()}>
          Upgrade
        </Button>
      </div>
    );
  const sub =
    mutations === undefined
      ? 'What the platform stack reports, as it reports it. The page is read-only: nothing here changes the stack.'
      : 'Platform stack version, component overrides, defaults, and control-plane lifecycle.';
  return (
    <div className="page">
      <PageHeader title="Platform" size={22} sub={sub} actions={headerActions} />
      {mutations?.banner}
      <ReadBody {...props} />
    </div>
  );
}
