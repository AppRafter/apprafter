// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Nodes page (WI-673): the node and resource read in front of the access states (B78),
// one node at a time. The read is the primary: a pending read is the reading panel, a
// rejected read is the fence or the couldn't-read panel, and a non-reached cluster is its
// access state with no fact, inspection or cached card under it. The two successful
// absences stay distinct, and a reached read that answers no report is a neutral gap.
// Selection is host-controlled: the chooser is the only source of `onSelectNode`, a choice
// the latest list does not carry substitutes nothing, and no callback fires on render, a
// rerender or a top change. The disk-pressure signal is the target's own cached status read,
// carried unchanged — signalled, not signalled, or Unknown with its reason, never a health
// verdict. An empty node list in the report is its own honest absence, worded apart from a
// choice the latest list no longer carries; a missing choice is never silently switched. The
// node inspection card is target-wide, its phase and previous result are the
// host's local display snapshot, and a snapshot that belongs to another target hides its
// operation and result here. Every visible fact is the report's own: the eight swap fields
// keep their raw Known values and their source, the API and SSH refusals keep their own
// words, and Core's provision classification is never re-derived. The page owns no clock
// (ages come from the `now` prop), no query, no effect, no transport and no operation start;
// its Stage and Progress are type-only views of the existing operation events. The optional
// `liveControl` is a header slot the host injects; its absence invents no Live state.
import type { ReactNode } from 'react';
import { Button } from '../../components/Button';
import { Card } from '../../components/Card';
import { SpinnerGapIcon } from '../../components/icons';
import { PageHeader } from '../../components/PageHeader';
import { formatBytes, formatCpu } from '../../components/resourceQuantity';
import { SegmentedControl } from '../../components/SegmentedControl';
import { CardRow } from '../../components/SettingRow';
import { SixNumberTable } from '../../components/SixNumberTable';
import { StatePanel } from '../../components/StatePanel';
import { StatusPill } from '../../components/StatusPill';
import type { ApiUnread } from '../../ipc/generated/ApiUnread';
import type { ClusterReach } from '../../ipc/generated/ClusterReach';
import type { Field } from '../../ipc/generated/Field';
import type { LiveRead } from '../../ipc/generated/LiveRead';
import type { NoClusterWhy } from '../../ipc/generated/NoClusterWhy';
import type { NodeReport } from '../../ipc/generated/NodeReport';
import type { NodeStatus } from '../../ipc/generated/NodeStatus';
import type { NodeStatusReport } from '../../ipc/generated/NodeStatusReport';
import type { OpId } from '../../ipc/generated/OpId';
import type { Outcome } from '../../ipc/generated/Outcome';
import type { SshUnread } from '../../ipc/generated/SshUnread';
import type { StatusReport } from '../../ipc/generated/StatusReport';
import type { SwapProvisionState } from '../../ipc/generated/SwapProvisionState';
import type { TopRead } from '../../ipc/generated/TopRead';
import type { TopReport } from '../../ipc/generated/TopReport';
import type { UiError } from '../../ipc/generated/UiError';
import type { Progress, Stage } from '../../ipc/operations';
import { relativeAge } from '../../state/ages';
import { type AccessActions, AccessState, ReadErrorState } from '../access/AccessState';

export interface NodesScreenProps {
  /** The read target's name, for the access panels' titles and the cache's own guard. */
  readonly target: string;
  /** The clock this page ages instants against — the host's, never an ambient one. */
  readonly now: number;
  /** The last contact that succeeded before this read: `null` is never shown as 0. */
  readonly lastContact: number | null;
  readonly actions: AccessActions;
  /**
   * The one node and resource read, already made: the page's primary gate. Local presentation
   * state only — not a new IPC envelope or contract.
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
   * The target's cached status read, when the host holds one: the pressure signal's only
   * source, and a secondary — its failure never flips this page's access.
   */
  readonly cachedStatus: LiveRead<StatusReport> | null;
  /** The host's selection; `null` shows the first node of the latest list, choosing nothing. */
  readonly selectedNode: string | null;
  /** The chooser's own user change; never called by a render, a rerender or a top change. */
  readonly onSelectNode: (name: string) => void;
  /**
   * The target inspection's local display snapshot: its association, its phase and the last
   * completed result the host retains. Not an operation handle — nothing starts from here.
   */
  readonly inspection: NodeInspectionView;
  /**
   * Local only: the inspection's start is in flight and its OpId has not been answered yet.
   * No id is invented for that wait — the phase it belongs to stays `idle` — and the card
   * says so while the last completed result keeps its own original age.
   */
  readonly inspectionStarting?: boolean;
  /** The inspection refresh the host supplies; the page only calls it. */
  readonly onRefreshInspection: () => void;
  /** A header action slot the host injects; absent, it invents no Live state. */
  readonly liveControl?: ReactNode;
  /** Optional D.12 action to prepare node reservations/swap (`node prep`). */
  readonly onPrepareNode?: () => void;
}

/**
 * The inspection's local phase: what the host's controller is showing right now. The ids,
 * stage and progress are presentation metadata the host read from the operation's events —
 * the page never subscribes, starts, cancels or decodes.
 */
export type NodeInspectionPhase =
  | { readonly kind: 'idle' }
  | {
      readonly kind: 'running';
      readonly id: OpId;
      readonly stage: Stage | null;
      readonly progress: Progress | null;
    }
  | { readonly kind: 'settled'; readonly id: OpId }
  | { readonly kind: 'failed'; readonly id: OpId | null; readonly error: UiError }
  | { readonly kind: 'cancelled'; readonly id: OpId };

/** One target's inspection snapshot: whose it is, where it stands, what last completed. */
export interface NodeInspectionView {
  /** The host's target association — metadata, never an authenticated authorization. */
  readonly target: string;
  readonly phase: NodeInspectionPhase;
  /** The last completed outcome the host retains, with its own receipt time. */
  readonly lastCompleted: {
    readonly at: number;
    readonly outcome: Extract<Outcome<NodeStatus>, { status: 'completed' }>;
  } | null;
}

type CompletedInspection = NonNullable<NodeInspectionView['lastCompleted']>;

const UNKNOWN = 'Unknown';

/** The eight swap fields in display order, each with its source's own label. */
type FieldKey =
  | 'kubeletVersion'
  | 'failSwapOn'
  | 'swapBehavior'
  | 'swapCapacity'
  | 'swapon'
  | 'swappiness'
  | 'gomemlimit'
  | 'provisionBreadcrumb';

const FIELDS: ReadonlyArray<{
  readonly key: FieldKey;
  readonly source: string;
  readonly api: boolean;
}> = [
  { key: 'kubeletVersion', source: 'from the kube API', api: true },
  { key: 'failSwapOn', source: 'from the kube API', api: true },
  { key: 'swapBehavior', source: 'from the kube API', api: true },
  { key: 'swapCapacity', source: 'from the kube API', api: true },
  { key: 'swapon', source: 'over SSH', api: false },
  { key: 'swappiness', source: 'over SSH', api: false },
  { key: 'gomemlimit', source: 'over SSH', api: false },
  { key: 'provisionBreadcrumb', source: 'over SSH', api: false },
];

/** The structured detail some carries, else its message; a payload is never parsed. */
function detailOf(error: UiError): string {
  const detail = error.fields.detail;
  return typeof detail === 'string' && detail.length > 0 ? detail : error.message;
}

/** The two no-cluster whys stay apart, as the reason line's own words. */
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

/** A reach's own reason, in lowercase words a field's sub or a note can carry. */
function reachWords(reach: ClusterReach): string {
  switch (reach.status) {
    case 'reached':
      return 'the cluster was reached';
    case 'no_cluster':
      return whyWords(reach.why);
    case 'not_bootstrapped':
      return 'bootstrap is not finished';
    case 'store_refused':
    case 'tool_missing':
    case 'unreachable':
    case 'unauthorized':
    case 'failed':
      return detailOf(reach.error);
    default: {
      // Exhaustive over the generated union: a new reach fails to compile, never quietly
      // reads as a reached one.
      const rest: never = reach;
      return rest;
    }
  }
}

/** Why the kube API's fields could not be read, in the refusal's own words. */
function apiUnreadWords(unread: ApiUnread): string {
  switch (unread.kind) {
    case 'not_reached':
      return `the kube API was not reached — ${reachWords(unread.reach)}`;
    case 'forbidden':
      return `the kube API refused — ${detailOf(unread.error)}`;
    case 'no_node':
      return 'the node was not in the cluster’s node list';
    default: {
      // Exhaustive over the generated union: a new refusal fails to compile.
      const rest: never = unread;
      return rest;
    }
  }
}

/** Why the SSH group could not be read, in each kind's own words; raw lines stay raw. */
function sshUnreadWords(unread: SshUnread): string {
  switch (unread.kind) {
    case 'tool_missing':
      return `ssh is unavailable — ${detailOf(unread.error)}`;
    case 'key_missing':
      return `the SSH key at ${unread.path} is missing`;
    case 'key_needs_passphrase':
      return `the SSH key at ${unread.path} needs a passphrase`;
    case 'key_refused':
      return 'the SSH key was refused';
    case 'host_unknown':
      return 'the SSH host is not known';
    case 'host_key_changed':
      return 'the SSH host key changed';
    case 'unreachable':
      return `ssh could not reach the node — ${unread.line}`;
    case 'no_answer':
      return `ssh received no answer within ${unread.secs} s`;
    case 'failed': {
      // No exit: the read never got ssh's answer — Desktop's own refusal of an unusable
      // target key pair before any ssh runs (WI-974), or a read that could not run at
      // all. The line carries why; a remote failure keeps its exit.
      const exit = unread.exit === null ? '' : ` (exit ${unread.exit})`;
      const line = unread.line === null ? '' : `: ${unread.line}`;
      return unread.exit === null
        ? `the SSH read could not run${line}`
        : `ssh failed${exit}${line}`;
    }
    default: {
      // Exhaustive over the generated union: a new refusal fails to compile.
      const rest: never = unread;
      return rest;
    }
  }
}

/**
 * The owner-visible remedy or verification for the SSH refusals where the desktop and the CLI
 * can legitimately differ — guidance worded from this repository's own policy, never a claim
 * about the node beyond the reason's own words. Desktop connects with one key file: the
 * private half of the target's configured SSH key when the target names one (WI-974),
 * otherwise its default. The desktop's ssh reads no SSH configuration, uses no agent and
 * accepts only an already recorded host key (deliberate, unchanged here); the CLI's ssh may
 * use the terminal's agent and SSH configuration and records a first host key. No remedy
 * weakens either client's policy, and none tells anyone to remove a key's encryption: the
 * terminal CLI read is the comparison an owner can run. A refusal without a supported remedy
 * (a changed key, an unreachable node, a hung answer, a missing tool) invents none.
 */
function sshRemedyWords(unread: SshUnread): string | null {
  switch (unread.kind) {
    case 'key_missing':
      return `Desktop connects with one key file only — ${unread.path} — the private half of the target's configured SSH key when the target names one (the Target screen shows it), otherwise Desktop's default. It reads no ~/.ssh/config and no agent, so it cannot offer a key your terminal's SSH configuration or agent provides. Restore the file the target names, or compare with apprafter node status in a terminal.`;
    case 'key_needs_passphrase':
      return `The key file Desktop connects with (${unread.path} — the private half of the target's configured SSH key when the target names one) is encrypted. Desktop never asks for a passphrase and uses no agent, by design: its reads must not block on a prompt. The CLI may connect because your terminal's ssh agent holds this key or your ~/.ssh/config supplies another — apprafter node status in a terminal is the comparison.`;
    case 'key_refused':
      return 'The node did not accept the one key file Desktop connects with — the private half of the target’s configured SSH key when the target names one, otherwise Desktop’s default. Desktop reads no ~/.ssh/config and uses no agent, so a different key your terminal session offers — as the CLI’s ssh would — is not offered here. Verify the public key matching that file is authorized on the node, or compare with apprafter node status in a terminal.';
    case 'host_unknown':
      return 'Desktop accepts only a host key already recorded for this target and never records one or prompts. A first apprafter node status from a terminal records the node’s host key; after that, refresh the inspection here.';
    default:
      return null;
  }
}

/** Core's own provision classification, word for word — never re-derived or re-graded. */
function verdictText(state: SwapProvisionState): string {
  switch (state.status) {
    case 'active':
      return state.size === null ? 'Active' : `Active (${state.size})`;
    case 'skipped_by_env':
      return 'Skipped by environment';
    case 'ineligible':
      return 'Ineligible';
    case 'eligible_not_applied':
      return 'Eligible, not applied';
    case 'provision_failed':
      return 'Provision failed';
    case 'orphan_swapfile':
      return 'Orphan swapfile';
    case 'unknown':
      return UNKNOWN;
    default: {
      // Exhaustive over the generated union: a new verdict fails to compile, never quietly
      // renders as an applied one.
      const rest: never = state;
      return rest;
    }
  }
}

/** The group-level reason an API field may carry: the API refusal, or the config read alone. */
function apiReasonForField(report: NodeStatusReport, key: FieldKey): string | null {
  if (report.apiUnread !== null) return apiUnreadWords(report.apiUnread);
  if ((key === 'failSwapOn' || key === 'swapBehavior') && report.configUnread !== null) {
    return `the kubelet config was not read — ${report.configUnread}`;
  }
  return null;
}

/** One rendered field cell: the raw value, or its honest absence with its source's words. */
function fieldCell(
  field: Field,
  source: string,
  reason: string | null,
): {
  value: string;
  sub: string;
} {
  if (field.status === 'known') return { value: field.value, sub: source };
  if (reason !== null) return { value: UNKNOWN, sub: `${source} — ${reason}` };
  // The source answered without the field: an honest gap, never a fabricated value.
  return { value: 'No value reported', sub: source };
}

/** The primary read, classified once for the whole page. */
type TopView =
  | { readonly kind: 'pending' }
  | { readonly kind: 'rejected'; readonly error: UiError }
  | { readonly kind: 'unreached'; readonly reach: ClusterReach }
  | { readonly kind: 'no_report' }
  | { readonly kind: 'no_nodes' }
  | { readonly kind: 'no_node_list' }
  | { readonly kind: 'report'; readonly report: TopReport };

function topViewOf(top: NodesScreenProps['topRead']): TopView {
  if (top.status === 'pending') return { kind: 'pending' };
  if (top.status === 'error') return { kind: 'rejected', error: top.error };
  if (top.value.reach.status !== 'reached') {
    return { kind: 'unreached', reach: top.value.reach };
  }
  const read = top.value.report;
  if (read === null) return { kind: 'no_report' };
  if (read.status === 'no_nodes') return { kind: 'no_nodes' };
  if (read.status === 'no_node_list') return { kind: 'no_node_list' };
  return { kind: 'report', report: read.report };
}

/** The cached pressure, classified once: eligible, or Unknown with its own honest reason. */
function cachedPressureView(
  cached: LiveRead<StatusReport> | null,
  target: string,
):
  | { readonly kind: 'eligible'; readonly signalled: boolean; readonly at: number }
  | { readonly kind: 'unknown'; readonly reason: string } {
  if (cached === null) {
    return { kind: 'unknown', reason: 'no cached status read is available' };
  }
  if (cached.reach.status !== 'reached') {
    return {
      kind: 'unknown',
      reason: `the cached status read did not reach the cluster — ${reachWords(cached.reach)}`,
    };
  }
  if (cached.report === null) {
    return { kind: 'unknown', reason: 'the cached status read answered no report' };
  }
  if (cached.report.target.name !== target) {
    return {
      kind: 'unknown',
      reason: `the cached status is for ${cached.report.target.name}, not this target`,
    };
  }
  const platform = cached.report.platform;
  if (platform.status === 'not_read') {
    return {
      kind: 'unknown',
      reason: `the platform stack was not read in the cached status — ${detailOf(platform.error)}`,
    };
  }
  if (platform.status === 'not_checked') {
    return {
      kind: 'unknown',
      reason: 'the platform stack was not checked in the cached status',
    };
  }
  if (platform.value === null) {
    return { kind: 'unknown', reason: 'the cached status carries no platform stack' };
  }
  return { kind: 'eligible', signalled: cached.report.summary.nodeDiskPressure, at: cached.at };
}

/** The selected node's kubelet fact: associated, or Unknown with the association's words. */
function kubeletCell(
  inspection: NodeInspectionView,
  target: string,
  selectedName: string,
): { value: string; sub: string } {
  if (inspection.target !== target) {
    return { value: UNKNOWN, sub: 'the last inspection belongs to a different target' };
  }
  const completed = inspection.lastCompleted;
  if (completed === null) {
    return { value: UNKNOWN, sub: 'the node has not been inspected yet' };
  }
  if (completed.outcome.result.status !== 'read') {
    return { value: UNKNOWN, sub: 'the last inspection read no node report' };
  }
  const report = completed.outcome.result.report;
  const swap = report.swap;
  if (swap.nodeName !== selectedName) {
    return {
      value: UNKNOWN,
      sub:
        swap.nodeName === null
          ? 'the last inspection reported no node name'
          : `the last inspection reported ${swap.nodeName}`,
    };
  }
  return fieldCell(
    swap.kubeletVersion,
    'from the kube API',
    apiReasonForField(report, 'kubeletVersion'),
  );
}

/** One honest local line: the page's own state, outside any card row. */
function LocalState({ children }: { children: ReactNode }) {
  return <p className="nodes-local-state">{children}</p>;
}

function MachineCard({ node, machineSku }: { node: NodeReport; machineSku: string | null }) {
  return (
    <Card title="Machine">
      <CardRow label="Node" value={node.name} />
      <CardRow label="Machine type" value={machineSku ?? UNKNOWN} />
      <CardRow label="CPU capacity" value={formatCpu(node.cpu.capacity)} />
      <CardRow label="Memory capacity" value={formatBytes(node.memory.capacity)} />
      <CardRow label="Disk capacity" value={formatBytes(node.disk.capacity)} />
    </Card>
  );
}

function StatusCard({
  node,
  cachedStatus,
  target,
  now,
}: {
  node: NodeReport;
  cachedStatus: LiveRead<StatusReport> | null;
  target: string;
  now: number;
}) {
  const readiness = node.ready ? 'Ready' : 'NotReady';
  const state = node.cordoned ? `${readiness} · cordoned` : readiness;
  const pressure = cachedPressureView(cachedStatus, target);
  return (
    <Card title="Status">
      <CardRow label="Readiness" value={state} />
      <CardRow
        label="Disk pressure (cached status)"
        sub={
          pressure.kind === 'eligible'
            ? 'Target-level signal from the cached status read, not a per-node measurement.'
            : pressure.reason
        }
        value={
          pressure.kind === 'eligible' ? (
            <StatusPill tone={pressure.signalled ? 'warn' : 'neutral'} dot>
              {pressure.signalled ? 'Signalled in cached status' : 'Not signalled in cached status'}
            </StatusPill>
          ) : (
            UNKNOWN
          )
        }
      />
      {pressure.kind === 'eligible' && (
        <CardRow
          label="Cached status as of"
          value={`${new Date(pressure.at).toISOString()} · ${relativeAge(pressure.at, now)}`}
        />
      )}
    </Card>
  );
}

function KubernetesCard({
  inspection,
  now,
  target,
  selectedName,
}: {
  inspection: NodeInspectionView;
  now: number;
  target: string;
  selectedName: string;
}) {
  const kubelet = kubeletCell(inspection, target, selectedName);
  // The inspection attempt's own receipt time, beside the kubelet fact it yielded: the
  // target inspection's checked time, never the top read's and never a freshness verdict.
  // A foreign target hides the time with the value.
  const completed = inspection.target === target ? inspection.lastCompleted : null;
  return (
    <Card title="Kubernetes">
      <CardRow label="Kubelet version" value={kubelet.value} sub={kubelet.sub} />
      {completed !== null && (
        <CardRow
          label="Target inspection checked"
          value={`${new Date(completed.at).toISOString()} · ${relativeAge(completed.at, now)}`}
        />
      )}
    </Card>
  );
}

/** The completed outcome's own facts: the verdict, the fields, the refusals — never rebuilt. */
function CompletedResult({ completed }: { completed: CompletedInspection }) {
  const outcome = completed.outcome;
  if (outcome.result.status === 'no_address') {
    return (
      <LocalState>
        {`No public address for server ${outcome.result.serverId} — nothing was inspected.`}
      </LocalState>
    );
  }
  const report = outcome.result.report;
  const swap = report.swap;
  const sshReason = report.sshUnread === null ? null : sshUnreadWords(report.sshUnread);
  const sshRemedy = report.sshUnread === null ? null : sshRemedyWords(report.sshUnread);
  return (
    <>
      <CardRow label="Swap provision" value={verdictText(swap.state)} />
      {(swap.state.status === 'ineligible' || swap.state.status === 'provision_failed') && (
        <CardRow label="Detail" value={swap.state.detail} />
      )}
      <CardRow label="Node name (reported)" value={swap.nodeName ?? UNKNOWN} />
      {FIELDS.map((field) => {
        const reason = field.api ? apiReasonForField(report, field.key) : sshReason;
        const cell = fieldCell(swap[field.key], field.source, reason);
        return <CardRow key={field.key} label={field.key} value={cell.value} sub={cell.sub} />;
      })}
      {report.apiUnread !== null && (
        <p className="nodes-note">{`The kube API group could not be read — ${apiUnreadWords(report.apiUnread)}`}</p>
      )}
      {report.configUnread !== null && (
        <p className="nodes-note">{`The kubelet config was not read — ${report.configUnread}`}</p>
      )}
      {report.sshUnread !== null && (
        <>
          <p className="nodes-note">{`The SSH group could not be read — ${sshUnreadWords(report.sshUnread)}`}</p>
          <p className="nodes-note">The SSH facts are incomplete in this result.</p>
          {sshRemedy !== null && <p className="nodes-note">{sshRemedy}</p>}
        </>
      )}
    </>
  );
}

/** The host's retained previous result, always labelled — it is never shown as fresh. */
function PreviousResult({
  completed,
  now,
}: {
  completed: CompletedInspection | null;
  now: number;
}) {
  if (completed === null) return null;
  return (
    <>
      <p className="nodes-prev-title">Previous result</p>
      <CardRow
        label="Checked"
        value={`${new Date(completed.at).toISOString()} · ${relativeAge(completed.at, now)}`}
      />
      <CompletedResult completed={completed} />
    </>
  );
}

function InspectionPhase({
  phase,
  starting = false,
  completed,
  now,
}: {
  phase: NodeInspectionPhase;
  starting?: boolean;
  completed: CompletedInspection | null;
  now: number;
}) {
  if (phase.kind === 'idle') {
    if (starting) {
      // A start is in flight and no OpId has been answered: the honest local wait, never a
      // fabricated id or phase, and a retained previous result keeps its original age here.
      return (
        <>
          <LocalState>Starting inspection…</LocalState>
          <PreviousResult completed={completed} now={now} />
        </>
      );
    }
    // Not checked: the page starts nothing — the host's controller owns the operation.
    return <LocalState>Not checked yet.</LocalState>;
  }
  if (phase.kind === 'failed') {
    return (
      <>
        {phase.id !== null && <CardRow label="Operation" value={String(phase.id)} />}
        <LocalState>{`The inspection failed — ${detailOf(phase.error)}`}</LocalState>
        <PreviousResult completed={completed} now={now} />
      </>
    );
  }
  if (phase.kind === 'cancelled') {
    // The phase is local metadata; no cleanup or cancellation outcome is claimed here.
    return (
      <>
        <CardRow label="Operation" value={String(phase.id)} />
        <LocalState>The inspection was cancelled.</LocalState>
        <PreviousResult completed={completed} now={now} />
      </>
    );
  }
  if (phase.kind === 'running') {
    return (
      <>
        <CardRow label="Operation" value={String(phase.id)} />
        {phase.stage !== null && (
          <CardRow
            label="Stage"
            value={`${phase.stage.index}/${phase.stage.total}`}
            sub={phase.stage.title}
          />
        )}
        {phase.progress !== null && (
          <CardRow
            label="Progress"
            value={
              phase.progress.total === null
                ? `${phase.progress.done} ${phase.progress.unit}`
                : `${phase.progress.done}/${phase.progress.total} ${phase.progress.unit}`
            }
          />
        )}
        <PreviousResult completed={completed} now={now} />
      </>
    );
  }
  if (completed === null) {
    // Settled without a retained result is an honest gap, never a fabricated one.
    return <LocalState>The inspection finished without a completed result to show.</LocalState>;
  }
  return (
    <>
      <CardRow
        label="Checked"
        value={`${new Date(completed.at).toISOString()} · ${relativeAge(completed.at, now)}`}
      />
      <CompletedResult completed={completed} />
    </>
  );
}

/** The target machine's inspection card: explicitly target-wide, never a per-node report. */
function InspectionCard({
  inspection,
  inspectionStarting = false,
  onRefreshInspection,
  target,
  now,
}: {
  inspection: NodeInspectionView;
  inspectionStarting?: boolean;
  onRefreshInspection: () => void;
  target: string;
  now: number;
}) {
  const associated = inspection.target === target;
  // Refresh waits only on an inspection that is this target's and still going: a run whose
  // events stream, or a start whose OpId has not been answered yet.
  const busy = associated && (inspection.phase.kind === 'running' || inspectionStarting);
  return (
    <Card title="Node inspection">
      <LocalState>Target-wide — the inspection reads the target machine, not one node.</LocalState>
      <CardRow
        label="Refresh inspection"
        control={
          <Button onClick={onRefreshInspection} disabled={busy}>
            Refresh
          </Button>
        }
      />
      {associated ? (
        <InspectionPhase
          phase={inspection.phase}
          starting={associated && inspectionStarting}
          completed={inspection.lastCompleted}
          now={now}
        />
      ) : (
        <LocalState>
          This inspection belongs to a different target, so its operation and result are hidden
          here.
        </LocalState>
      )}
    </Card>
  );
}

function NodesFacts(props: NodesScreenProps & { readonly report: TopReport }) {
  const { report, selectedNode } = props;
  // The local starting marker is presentation only: false unless the host said true.
  const inspectionStarting = props.inspectionStarting === true;
  // A null selection shows the first node of the list and calls nothing: the chooser alone
  // is the source of a selection.
  const first = report.nodes[0];
  const chosen = selectedNode ?? first?.name ?? null;
  const selected =
    chosen === null ? undefined : report.nodes.find((node: NodeReport) => node.name === chosen);
  const inspection = (
    <InspectionCard
      inspection={props.inspection}
      inspectionStarting={inspectionStarting}
      onRefreshInspection={props.onRefreshInspection}
      target={props.target}
      now={props.now}
    />
  );
  // An empty node list is a genuinely empty read, not a vanished choice: it says so itself,
  // and it is never worded as if a chosen node had gone missing. The target-wide inspection
  // stays below it — it reads the target machine, not one node.
  if (report.nodes.length === 0) {
    return (
      <>
        <StatePanel
          tone="neutral"
          title="The report’s node list is empty"
          text="The cluster was reached, but the report carried an empty node list: there is no node to show, and no choice is invented."
        />
        {inspection}
      </>
    );
  }
  return (
    <>
      <div className="nodes-chooser">
        <span className="nodes-chooser-label">Node</span>
        <SegmentedControl
          ariaLabel="Node"
          value={chosen ?? ''}
          options={report.nodes.map((node: NodeReport) => ({
            value: node.name,
            label: node.name,
          }))}
          onChange={props.onSelectNode}
        />
      </div>
      {selected === undefined ? (
        <>
          <StatePanel
            tone="neutral"
            title="The chosen node is not in this read"
            text="The latest node list does not carry the chosen node, so its facts are not shown and no other node’s facts are substituted."
            meta={chosen}
          />
          {inspection}
        </>
      ) : (
        <div className="nodes-grid">
          <MachineCard node={selected} machineSku={props.machineSku} />
          <StatusCard
            node={selected}
            cachedStatus={props.cachedStatus}
            target={props.target}
            now={props.now}
          />
          <KubernetesCard
            inspection={props.inspection}
            now={props.now}
            target={props.target}
            selectedName={selected.name}
          />
          <div className="nodes-wide">
            <Card title="Resources">
              <SixNumberTable
                node={selected}
                cpuMemAbsent={report.cpuMemAbsent}
                diskAbsent={report.diskAbsent}
              />
            </Card>
          </div>
          <div className="nodes-wide">{inspection}</div>
        </div>
      )}
    </>
  );
}

function NodesBody(props: NodesScreenProps) {
  const view = topViewOf(props.topRead);
  switch (view.kind) {
    case 'pending':
      return <StatePanel icon={SpinnerGapIcon} spin title="Reading the nodes and resources…" />;
    case 'rejected':
      return (
        <ReadErrorState
          target={props.target}
          error={view.error}
          lastContact={props.lastContact}
          now={props.now}
          actions={props.actions}
        />
      );
    case 'unreached':
      // B78: the reach alone decides access. No fact, inspection or cached card shows under
      // a non-reached cluster, whatever the secondary reads may carry.
      return (
        <AccessState
          target={props.target}
          reach={view.reach}
          lastContact={props.lastContact}
          now={props.now}
          actions={props.actions}
        />
      );
    case 'no_report':
      return (
        <StatePanel
          tone="neutral"
          title="No node and resource report in this read"
          text="The cluster was reached, but this read answered no report: nothing is inferred here."
        />
      );
    case 'no_nodes':
      return (
        <StatePanel
          tone="neutral"
          title="No nodes in this cluster"
          text="The cluster was reached and reports no nodes: there is no node to show."
        />
      );
    case 'no_node_list':
      return (
        <StatePanel
          tone="neutral"
          title="No node list in this read"
          text="The cluster was reached, but this read carried no node list: nothing is inferred here."
        />
      );
    case 'report':
      return <NodesFacts {...props} report={view.report} />;
    default: {
      // Exhaustive over the local view union: a new kind fails to compile.
      const rest: never = view;
      return rest;
    }
  }
}

export function NodesScreen(props: NodesScreenProps) {
  return (
    <div className="page nodes-page">
      <PageHeader
        title="Nodes"
        size={22}
        sub="The node and resource read, one node at a time, with the target’s cached pressure signal and its own inspection. Facts only: every number, verdict and reason is the read’s or the inspection’s own."
        actions={
          props.onPrepareNode !== undefined ? (
            <div className="read-tab-preview-controls">
              <Button size={28} onClick={props.onPrepareNode}>
                Prepare node…
              </Button>
              {props.liveControl}
            </div>
          ) : (
            props.liveControl
          )
        }
      />
      <NodesBody {...props} />
    </div>
  );
}
