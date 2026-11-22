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
import type { ReactNode } from 'react';
import { Card } from '../../components/Card';
import { SpinnerGapIcon } from '../../components/icons';
import { PageHeader } from '../../components/PageHeader';
import { CardRow } from '../../components/SettingRow';
import { StatePanel } from '../../components/StatePanel';
import type { ConditionView } from '../../ipc/generated/ConditionView';
import type { HistoryEntry } from '../../ipc/generated/HistoryEntry';
import type { LiveRead } from '../../ipc/generated/LiveRead';
import type { PlatformDetail } from '../../ipc/generated/PlatformDetail';
import type { PlatformReport } from '../../ipc/generated/PlatformReport';
import type { UiError } from '../../ipc/generated/UiError';
import { relativeAge } from '../../state/ages';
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

/** A raw instant stays visible, with its age against the given clock; parsing is display only. */
function instantCell(raw: string | null, now: number): ReactNode {
  if (raw === null) return NOT_REPORTED;
  return `${raw} · ${relativeAge(Date.parse(raw), now)}`;
}

function VersionCard({ stack }: { stack: PlatformDetail }) {
  return (
    <Card title="Version">
      <CardRow label="Current version" value={reported(stack.view.versions.current)} />
      <CardRow label="Target version" value={reported(stack.view.versions.target)} />
      <CardRow label="Pin" value={pinText(stack.pin)} />
      <CardRow label="Auto-upgrade" value={autoUpgradeText(stack.autoUpgrade)} />
      <CardRow label="Tier" value={tierText(stack.tier)} />
    </Card>
  );
}

function AvailabilityCard({ stack, now }: { stack: PlatformDetail; now: number }) {
  const check = stack.view.versions.lastUpstreamCheck;
  return (
    <Card title="Availability">
      <CardRow
        label="Available version (reported)"
        value={reported(stack.view.versions.available)}
      />
      <CardRow
        label="Last upstream check"
        value={check === null ? NOT_REPORTED : relativeAge(Date.parse(check), now)}
        sub={check === null ? undefined : check}
      />
    </Card>
  );
}

function DefaultsCard({ stack }: { stack: PlatformDetail }) {
  return (
    <Card title="Defaults">
      <CardRow label="Autoscaling" value={stack.defaults.autoscale ?? 'Full (default)'} />
      <CardRow label="Default environment" value={stack.defaults.defaultEnvironment ?? 'Unset'} />
      <CardRow label="Channel" value={reported(stack.channel)} />
    </Card>
  );
}

function ConditionsCard({ stack, now }: { stack: PlatformDetail; now: number }) {
  const conditions = stack.view.conditions;
  return (
    <Card title="Conditions" note="Not current: left on the stack by a newer release">
      <div className="data-table-scroll">
        <table className="data-table platform-table" aria-label="Conditions">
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
            {conditions.length === 0 ? (
              // An empty conditions list says so in the table's own columns; bare headers
              // would read as a broken table, not as an honest absence.
              <EmptyRow span={6} text="No conditions were carried in this report." />
            ) : (
              conditions.map((condition: ConditionView) => (
                <tr key={condition.type}>
                  <td>
                    {condition.type}
                    {condition.notCurrent && (
                      <span className="platform-not-current">Not current</span>
                    )}
                  </td>
                  <td>{condition.status}</td>
                  <td>{condition.reason}</td>
                  <td>{condition.message}</td>
                  <td>{polarityText(condition.polarity)}</td>
                  <td>{instantCell(condition.lastTransition, now)}</td>
                </tr>
              ))
            )}
          </tbody>
        </table>
      </div>
    </Card>
  );
}

function ComponentsCard({ stack }: { stack: PlatformDetail }) {
  const { rows, versionsReported } = stack.components;
  // Two honest absences stay apart: the operator named no versions, and where rows still
  // exist they are the stack's own held overrides — visible, never absorbed into a blank.
  const note = versionsReported
    ? undefined
    : rows.length === 0
      ? 'Not reported by the operator'
      : 'Versions were not reported by the operator; the rows below are the stack’s own overrides';
  return (
    <Card title="Components" note={note}>
      <div className="data-table-scroll">
        <table className="data-table platform-table" aria-label="Components">
          <thead>
            <tr>
              <th scope="col">Component</th>
              <th scope="col">Version</th>
              <th scope="col">Frozen at</th>
            </tr>
          </thead>
          <tbody>
            {rows.length === 0 ? (
              <EmptyRow
                span={3}
                text="No components were reported: the operator named no versions and no overrides are held."
              />
            ) : (
              rows.map((row) => (
                <tr key={row.name}>
                  <td>{row.name}</td>
                  <td>{reported(row.version)}</td>
                  <td>{pinText(row.frozenAt)}</td>
                </tr>
              ))
            )}
          </tbody>
        </table>
      </div>
    </Card>
  );
}

function HistoryCard({ stack, now }: { stack: PlatformDetail; now: number }) {
  // Presentation only: the first five of the stack's own order, never a re-sort.
  const shown = stack.history.slice(0, 5);
  const more = stack.history.length - shown.length;
  return (
    <Card title="History">
      <div className="data-table-scroll">
        <table className="data-table platform-table" aria-label="History">
          <thead>
            <tr>
              <th scope="col">Version</th>
              <th scope="col">Applied</th>
              <th scope="col">Outcome</th>
            </tr>
          </thead>
          <tbody>
            {shown.length === 0 ? (
              // An empty history says so in the table's own columns: no entries were carried,
              // which bare headers would leave for the operator to guess at.
              <EmptyRow span={3} text="No history was carried in this report." />
            ) : (
              shown.map((entry: HistoryEntry) => (
                <tr key={`${entry.version}-${entry.appliedAt ?? 'none'}`}>
                  <td>{entry.version}</td>
                  <td>{instantCell(entry.appliedAt, now)}</td>
                  <td>{entry.outcome}</td>
                </tr>
              ))
            )}
          </tbody>
        </table>
      </div>
      {more > 0 && <p className="platform-more">… and {more} more</p>}
    </Card>
  );
}

function Facts({ stack, now }: { stack: PlatformDetail; now: number }) {
  return (
    <div className="platform-grid">
      <VersionCard stack={stack} />
      <AvailabilityCard stack={stack} now={now} />
      <DefaultsCard stack={stack} />
      <div className="platform-wide">
        <ConditionsCard stack={stack} now={now} />
      </div>
      <div className="platform-wide">
        <ComponentsCard stack={stack} />
      </div>
      <div className="platform-wide">
        <HistoryCard stack={stack} now={now} />
      </div>
    </div>
  );
}

function ReadBody({ target, now, lastContact, actions, read }: PlatformScreenProps) {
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
  return <Facts stack={value.report.stack} now={now} />;
}

export function PlatformScreen(props: PlatformScreenProps) {
  return (
    <div className="page">
      <PageHeader
        title="Platform"
        size={22}
        sub="What the platform stack reports, as it reports it. The page is read-only: nothing here changes the stack."
        actions={props.liveControl}
      />
      <ReadBody {...props} />
    </div>
  );
}
