// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The D.5 commands' mock (WI-813): every one of the twelve answers from in-memory state, behind
// index.ts's lock gate — never a default always-success. The live reads answer the
// generated Core fixtures (`d5-fixtures.ts`: prod-eu the measured/healthy cases, staging the
// honest absences, an unknown target the store's own refusal), and a live read is genuinely
// cancellable while in flight: `read_cancel` trips the page's own read id, as Rust's reservation
// does, and a duplicate active id is refused without replacing the original. The D.6 app list
// (WI-1053) and the D.6 app status (WI-1057) ride the same live-read machinery: the list's rows
// the demo cluster's own honest table, the status read selector-aware — the registration and
// the optional workload pick select the answer, the same selectors coalescing natively — with
// a chooser, an unknown pick, an unsynced bundle, a zero-pod list and a missing registration
// among its typed answers.
// The node status read runs the existing operation lifecycle (`engine.startRead`), its finished
// Outcome a generated node answer. The D.6 app-logs operation (WI-1065) runs the same existing
// lifecycle: a finite read streams one line per stream and ends completed with its typed
// `AppLogs` (`--tail=0` honestly streams nothing and still `ran`s — never the refusal's shape),
// a follow streams and STAYS RUNNING until the page's `op_cancel` or a lock ends it cancelled
// (the run is held; a follow never ends but by a stop), an unknown registration is a completed
// typed `refused`/`missing` answer, and a target the store does not hold answers its OpId and
// fails with the store's own refusal. The notifier and the inbox keep the mock's own small honest
// state — pulses that have never been read say so (null reach, null times, unknown health), the
// inbox starts with its two demo entries, and marks and toggles really persist for the session.
import { emit } from '@tauri-apps/api/event';
import type { AddHints } from '../generated/AddHints';
import type { AddSourceRead } from '../generated/AddSourceRead';
import type { AppListRow } from '../generated/AppListRow';
import type { AppRestartScope } from '../generated/AppRestartScope';
import type { BundleSummary } from '../generated/BundleSummary';
import type { ClaimFacts } from '../generated/ClaimFacts';
import { CORE_ERROR_CODES } from '../generated/core-errors';
import { DESKTOP_ERROR_CODES } from '../generated/errors';
import { INBOX_CHANGED, PULSE_CHANGED } from '../generated/events';
import { D5_FIXTURES } from '../generated/fixtures/d5-reports';
import type { ImagePin } from '../generated/ImagePin';
import type { ImageStatus } from '../generated/ImageStatus';
import type { InboxId } from '../generated/InboxId';
import type { InboxItem } from '../generated/InboxItem';
import type { LocalScaffoldArgs } from '../generated/LocalScaffoldArgs';
import type { LocalScaffoldSuggestions } from '../generated/LocalScaffoldSuggestions';
import type { MigrationPlanDetail } from '../generated/MigrationPlanDetail';
import type { MigrationPlanRow } from '../generated/MigrationPlanRow';
import type { NamedPlan } from '../generated/NamedPlan';
import type { NamedRegistration } from '../generated/NamedRegistration';
import type { NotifierInfo } from '../generated/NotifierInfo';
import type { OpEvent } from '../generated/OpEvent';
import type { PlanView } from '../generated/PlanView';
import type { PodFact } from '../generated/PodFact';
import type { SecretRefFact } from '../generated/SecretRefFact';
import type { SelectedValidation } from '../generated/SelectedValidation';
import type { SelectedWorkload } from '../generated/SelectedWorkload';
import type { ServiceFacts } from '../generated/ServiceFacts';
import type { SiblingFacts } from '../generated/SiblingFacts';
import type { StandaloneScaffoldArgs } from '../generated/StandaloneScaffoldArgs';
import type { JsonValue } from '../generated/serde_json/JsonValue';
import type { TargetPulse } from '../generated/TargetPulse';
import type { UiError } from '../generated/UiError';
import type { WorkloadDetail } from '../generated/WorkloadDetail';
import type { WorkloadRef } from '../generated/WorkloadRef';
import { appRollbackAnswer, appRollbackArgsOf, ROLLBACKS } from './app-rollback';
import { appUnpinAnswer, appUnpinArgsOf, type PinFact } from './app-unpin';
import { backupHandlers } from './backup';
import {
  type NodeFixtureId,
  nodeOutcome,
  type PlatformFixtureId,
  platformFixture,
  type StatusFixtureId,
  statusFixture,
  type TopFixtureId,
  topFixture,
} from './d5-fixtures';
import { dataHandlers } from './data';
import {
  migrationApproveAnswer,
  migrationApproveArgsOf,
  migrationPlanKey,
  seedPlanPhases,
} from './migration-approve';
import { migrationRejectAnswer, migrationRejectArgsOf } from './migration-reject';
import { networkingHandlers } from './networking';
import type { Handler, MockOps, MockRun } from './ops';
import {
  applyPlatformOverlay,
  type PlatformMutationOverlay,
  platformOpsHandlers,
} from './platform_ops';
import type { MockStore } from './targets';

/** The named target's generated cases: one id per read family. */
export interface Cases {
  status: StatusFixtureId;
  top: TopFixtureId;
  platform: PlatformFixtureId;
  node: NodeFixtureId;
}

/** Rust's exact existing cancelled error, the one answer a cancelled read may give. */
const cancelled = (): UiError => ({
  code: CORE_ERROR_CODES.OP_CANCELLED,
  message: 'operation cancelled',
  help: null,
  causes: [],
  fields: {},
});

/** prod-eu's generated cases, every unlisted target's answer; the harness's merge base. */
export const PROD_EU_CASES: Cases = {
  status: 'status-healthy',
  top: 'top-measured-with-other',
  platform: 'platform-stack',
  node: 'node-active-full',
};

/** Which generated case each named target answers; an unlisted target answers prod-eu's. */
const CASES: Record<string, Cases> = {
  'prod-eu': PROD_EU_CASES,
  staging: {
    status: 'status-upgrade-available',
    top: 'top-no-nodes',
    platform: 'platform-no-stack',
    node: 'node-no-address',
  },
};

/** The store's own refusal, spelled as target_show spells it. */
const storeRefused = (store: MockStore, name: string): UiError => {
  const available = [...store.reports.keys(), ...store.unreadable.map((t) => t.name)].sort();
  return {
    code: CORE_ERROR_CODES.TARGET_NOT_FOUND,
    message: `target \`${name}\` not found (available: ${available.join(', ')})`,
    help: null,
    causes: [],
    fields: { name, available },
  };
};

/** The mock's per-session D.5 state: the page's reads in flight, the toggles, the inbox. */
export interface MockD5 {
  /** A read id's trip while its read is in flight; settling removes it. */
  readonly pendingReads: Map<number, PendingRead>;
  /**
   * Every D.5 read, cancel and node ask this session saw, in order, with its own id — the
   * held-IPC harness's trace (WI-816). A kind's entry lands when the command ARRIVES. The
   * D.6 app list rides the same shared machinery (WI-1053), traced as its own kind.
   */
  readonly trace: {
    kind:
      | 'status'
      | 'top'
      | 'platform'
      | 'apps'
      | 'app-status'
      | 'approvals'
      | 'plan'
      | 'add-source'
      | 'add-hints'
      | 'validate'
      | 'add-scaffold-suggest'
      | 'add-scaffold-prepare'
      | 'scaffold-prepare'
      | 'read-cancel'
      | 'node-start'
      | 'app-logs-start'
      | 'app-open-start'
      | 'app-open-browser'
      | 'app-add-start'
      | 'app-remove-start'
      | 'app-restart-start'
      | 'app-rollback-start'
      | 'app-unpin-start'
      | 'migration-approve-start'
      | 'migration-reject-start'
      | (string & {});
    id: string;
  }[];
  /** Which read kinds wait for the harness instead of answering on their macrotask. */
  readonly holdReads: ReadonlySet<
    | 'status'
    | 'top'
    | 'platform'
    | 'apps'
    | 'app-status'
    | 'approvals'
    | 'plan'
    | 'add-source'
    | 'add-hints'
    | 'validate'
    | (string & {})
  >;
  /** The harness's per-target case override; genuine pack answers, routed, never rebuilt. */
  readonly cases: Map<string, Cases>;
  /** One target's notification preference; absent is enabled, as Rust's default-on. */
  readonly toggles: Map<string, boolean>;
  /** The session's inbox entries, newest first. */
  readonly inbox: InboxItem[];
  /** The next inbox id, for a demo append. */
  nextInboxId: number;
  /**
   * This install's live pin facts (WI-1123), keyed by exact
   * target + namespace + workload and seeded fresh from the immutable
   * `CR_FACTS` table at every install: the Unpin wire's releases move
   * exactly one entry here, and the WI-1120 status readback reads the same
   * map, so the two surfaces always agree.
   */
  readonly pins: Map<string, ImagePin>;
  /** This install's live MigrationPlan phases (WI-1185), shared by list, detail, and approve. */
  readonly planPhases: Map<string, string | null>;
}

/** One held-or-running read: its cancel trip, and the harness's settle. */
export interface PendingRead {
  /** The page's own cancel; identity-checked at settle, as before. */
  readonly trip: () => void;
  /** The harness settles a HELD read: value (its fixture), a refusal, or a cancel. */
  readonly settle: (
    outcome: { kind: 'value' } | { kind: 'refusal'; reason: string } | { kind: 'cancel' },
  ) => void;
}

/** The state of the last installMockIpc, for tests and the demo append. */
let current: MockD5 | null = null;

/** The D.5 state of the last installMockIpc; throws before it has run. */
export function mockD5(): MockD5 {
  if (current === null) throw new Error('mock IPC: installMockIpc() has not run');
  return current;
}

/**
 * Every pending live read goes at once — the shell's lock and quit cancel the
 * page's reads, and the mock's transition does the same (WI-813 correction
 * pass). Unknown or already-settled ids are unaffected, as Rust's are.
 */
export function cancelAllReads(): void {
  if (current === null) return;
  cancelAllReadsIn(current);
}

/** [`cancelAllReads`], against one state instance. */
function cancelAllReadsIn(d5: MockD5): void {
  for (const pending of [...d5.pendingReads.values()]) pending.trip();
}

/**
 * Two demo entries, as the native cycle would have appended them: an update (unread) and a
 * backup (already read). Ids are the mock's own opaque strings.
 */
const demoInbox = (): InboxItem[] => [
  {
    id: 'd5-inbox-1',
    at: 1_700_000_100_000,
    target: 'prod-eu',
    kind: 'update',
    title: 'A newer platform version is available',
    body: 'prod-eu can upgrade to a newer release.',
    read: false,
    section: 'platform',
    afterGap: null,
  },
  {
    id: 'd5-inbox-2',
    at: 1_700_000_050_000,
    target: 'prod-eu',
    kind: 'backup',
    title: 'Backup finished',
    body: "prod-eu's nightly backup completed.",
    read: true,
    section: 'backups',
    afterGap: null,
  },
];

/** The named target's cases, or `null` when the store has no such target. */
const casesOf = (store: MockStore, target: string): Cases | null => {
  if (!store.reports.has(target)) return null;
  return CASES[target] ?? PROD_EU_CASES;
};

/**
 * The named target's cases as the harness routes them (WI-816): a genuine-fixture override
 * wins for an existing target; a target the store does not hold refuses as itself. Genuine
 * pack answers routed, never rebuilt; accepted CASES data unchanged.
 */
export const routedCasesOf = (d5: MockD5, store: MockStore, target: string): Cases | null => {
  const storeCases = casesOf(store, target);
  return storeCases === null ? null : (d5.cases.get(target) ?? storeCases);
};

/** One live read for `target`, owned by `readId`, cancellable while pending. */
/** A failed read's answer (§4.12): the read's own classification, no report. */
const failedEnvelope = (error: UiError) => ({
  reach: { status: 'failed', error },
  report: null,
  at: D5_FIXTURES.at,
});

/** The live read's argument pair as Rust reads them: a JS-safe id, a named target. */
const readArgs = (args: unknown): { target: string; readId: number } | { invalid: string } => {
  const { target, readId } = (args ?? {}) as { target?: unknown; readId?: unknown };
  if (typeof target !== 'string' || target.length === 0) {
    return { invalid: 'invalid args "target": a named target is required' };
  }
  if (typeof readId !== 'number' || !Number.isSafeInteger(readId) || readId < 0) {
    return { invalid: 'invalid args "readId": a JS-safe non-negative integer is required' };
  }
  return { target, readId };
};

const liveRead = (
  d5: MockD5,
  store: MockStore,
  args: unknown,
  answer: (cases: Cases, target: string) => unknown,
  kind: string,
): Promise<unknown> => {
  // A read that cannot name its target is refused as its arguments are — exactly
  // what Tauri's own parser refuses, before any read exists.
  const parsed = readArgs(args);
  if ('invalid' in parsed) return Promise.reject(parsed.invalid);
  const { target, readId } = parsed;
  // A target the store does not hold is the store's own refusal, whatever the harness
  // routed: overrides route genuine answers for EXISTING targets only.
  const cases = routedCasesOf(d5, store, target);
  d5.trace.push({ kind, id: String(readId) });
  const settle = (resolve: (value: unknown) => void, reject: (reason?: unknown) => void) => {
    const trip = () => {
      if (d5.pendingReads.get(readId)?.trip === trip) d5.pendingReads.delete(readId);
      reject(cancelled());
    };
    const pending: PendingRead = {
      trip,
      settle: (outcome) => {
        if (d5.pendingReads.get(readId)?.trip !== trip) return;
        d5.pendingReads.delete(readId);
        if (outcome.kind === 'cancel') {
          reject(cancelled());
        } else if (outcome.kind === 'refusal') {
          resolve(failedEnvelope({ ...cancelled(), code: null, message: outcome.reason }));
        } else {
          resolve(
            cases === null ? failedEnvelope(storeRefused(store, target)) : answer(cases, target),
          );
        }
      },
    };
    d5.pendingReads.set(readId, pending);
    if (!d5.holdReads.has(kind)) {
      // The fixtures' own receipt epoch rides on the clone, as the pack generated it.
      // A macrotask, so a `read_cancel` that arrives first genuinely trips the read.
      setTimeout(() => pending.settle({ kind: 'value' }), 0);
    }
  };
  return new Promise((resolve, reject) => {
    if (d5.pendingReads.has(readId)) {
      // A duplicate active id: refused without replacing the original (B20).
      reject({
        code: DESKTOP_ERROR_CODES.INTERNAL,
        message: `read ${readId} is already running: cancel it first, or pick another id`,
        help: null,
        causes: [],
        fields: {},
      });
      return;
    }
    settle(resolve, reject);
  });
};

/** One pulse per target the store holds, honest about never having been read. */
const pulses = (store: MockStore, d5: MockD5): TargetPulse[] => {
  const neverRead = (target: string): TargetPulse => ({
    target,
    health: 'unknown',
    approvals: null,
    approvalsUnknownReason: null,
    reach: null,
    platformVersion: null,
    checkedAt: null,
    lastContact: null,
    nextCheck: null,
    enabled: d5.toggles.get(target) ?? true,
  });
  return [
    ...[...store.reports.keys()].map(neverRead),
    ...store.unreadable.map((entry) => ({ ...neverRead(entry.name), enabled: false })),
  ];
};

/**
 * The demo cluster's registration rows per target (D.6, WI-1053): the facts one
 * `app_list` read answers, whole and in list order — the same typed projection
 * Rust's real read moves. A target the demo cluster manages no registrations for
 * answers `[]` — the healthy empty list, never a null standing in for it — and a
 * target the store does not hold is the store's own refusal, as for every read.
 * The rows show the three honest health shapes: an agreeing bundle, a fold with a
 * degraded sibling masking a rollback pin, and a registration Argo CD has not
 * synced yet (unmeasured `null` facts, the registration's own verdict absent).
 */
const APP_ROWS: Record<string, AppListRow[]> = {
  'prod-eu': [
    {
      name: 'web-prod',
      env: 'production',
      destinationNamespace: 'web',
      workloads: 2,
      repo: 'git.example/acme/web',
      sync: 'Synced',
      health: {
        source: 'bundle',
        fold: { worst: 'Healthy', worstCount: 2, total: 2, pinned: 0 },
      },
      // The registration's OWN Argo verdict, beside the fold (WI-1161).
      argoHealth: 'Healthy',
    },
    {
      name: 'api-prod',
      env: 'production',
      destinationNamespace: 'api',
      workloads: 3,
      repo: 'ssh://git.example/acme/api',
      sync: 'Synced',
      health: {
        source: 'bundle',
        fold: { worst: 'Degraded', worstCount: 1, total: 3, pinned: 1 },
      },
      argoHealth: 'Degraded',
    },
    {
      name: 'docs-prod',
      env: null,
      destinationNamespace: 'docs',
      workloads: null,
      repo: null,
      sync: null,
      health: { source: 'registration', status: null },
      // Nothing synced: Argo CD has not health-checked it — absent, never invented.
    },
  ],
};

/** The named target's registration rows, cloned so a caller cannot mutate the table. */
const appRows = (target: string): AppListRow[] => structuredClone(APP_ROWS[target] ?? []);

/**
 * The demo cluster's wider-scope registrations (WI-1158): the rows only a non-default
 * READ scope surfaces, each with the visibility it asks for. `ops-prod` is managed but
 * lives in ANOTHER AppProject — all-projects (or project `ops`) territory; `helm-web`
 * is a raw, unlabelled YAML app — include-unmanaged territory. Both read as their own
 * READ-ONLY details: `operationsEligible` is false, because the existing operations
 * verify the default visibility (managed, AppProject `apps`) and neither row sits
 * inside it — a wider list scope never widens a write.
 */
const WIDER_ROWS: ReadonlyArray<{
  readonly row: AppListRow;
  readonly project: string;
  readonly managed: boolean;
}> = [
  {
    row: {
      name: 'ops-prod',
      env: 'production',
      destinationNamespace: 'ops',
      workloads: 1,
      repo: 'git.example/acme/ops',
      sync: 'Synced',
      health: {
        source: 'bundle',
        fold: { worst: 'Progressing', worstCount: 1, total: 1, pinned: 0 },
      },
    },
    project: 'ops',
    managed: true,
  },
  {
    row: {
      name: 'helm-web',
      env: 'production',
      destinationNamespace: 'web-helm',
      workloads: null,
      repo: 'https://git.example/acme/helm-web',
      sync: 'Synced',
      health: { source: 'registration', status: 'Healthy' },
    },
    project: 'apps',
    managed: false,
  },
];

/**
 * The demo target's rows under the requested READ scope (WI-1158): the base demo rows
 * are managed `apps` registrations — visible under the default scope and
 * every-projects, filtered OUT of a custom project's answer, exactly Rust's
 * allow-list filter — and each wider row only under the scope that surfaces it:
 * `ops-prod` under all-projects or project `ops`, `helm-web` only when the label
 * filter is dropped AND the project scope admits it. Same order rule as Rust's: the
 * order the demo cluster listed them in.
 */
const appRowsFor = (
  target: string,
  scope: { project: string; allProjects: boolean; allManaged: boolean },
): AppListRow[] => {
  const baseVisible = scope.allProjects || scope.project === 'apps';
  const rows = baseVisible ? appRows(target) : [];
  if (target !== 'prod-eu') return rows;
  for (const extra of WIDER_ROWS) {
    const inProject = scope.allProjects || scope.project === extra.project;
    const visible = extra.project === 'apps' ? scope.allManaged && inProject : inProject;
    if (visible) rows.push(structuredClone(extra.row));
  }
  return rows;
};

/**
 * The demo cluster's per-registration facts (D.6, WI-1057): what one `app_status`
 * read answers for a row the list rendered — the application label, the workloads
 * the registration deploys (namespace resolved), and the sibling scope, exactly as
 * Core's `registration_status_with` moves them. A target with no facts, or a
 * registration the target does not hold, answers `missing` — a reached report, the
 * exact get having answered and found nothing, never an error.
 */
interface DemoRegistration {
  /** The logical application label, `null` for the legacy unlabelled registration. */
  readonly application: string | null;
  /** Every workload the registration deploys, namespaces resolved. */
  readonly workloads: WorkloadRef[];
  /** The application's other per-environment registrations, as the scope answered. */
  readonly siblings: SiblingFacts;
  /**
   * The bundle overview (WI-1161), exactly what Core's composed read carries: the two
   * namespace-scoped bulk reads for a whole-bundle ask (no pick, more than one
   * workload), `not_requested` for an exact pick or a single workload read exactly, and
   * `no_workloads` for nothing reported. Absent is an answer predating the fact —
   * never an overview that ran and found nothing.
   */
  readonly bundle?: BundleSummary;
  /**
   * The registration's own list row, ONLY for a demo registration the Applications
   * list does not show (a per-environment sibling the demo reaches by its sibling row's
   * exact click): the row the sibling table showed, so the drill-in answers the same
   * facts the click promised. A listed registration's row comes from APP_ROWS.
   */
  readonly row?: AppListRow;
  /**
   * The AppProject the exact read enforces, when the demo records one — the facts
   * table's Project row. Absent is an answer predating the fact (unmeasured).
   */
  readonly project?: string;
  /** The requested Git revision (`spec.source.targetRevision`), when the demo records one
   *  (WI-1120) — held beside, never folded into, `syncRevision`. */
  readonly targetRevision?: string;
  /** The observed sync revision (`status.sync.revision`), when the demo records one. */
  readonly syncRevision?: string;
}

/**
 * The demo's per-environment SIBLING rows (WI-1161): the other registrations of one
 * logical application, each an `AppListRow` with its real environment label, destination
 * namespace, sync verdict and health. HEALTH is the registration's OWN Argo verdict
 * (`argoHealth`) held beside the child roll-up (`health`) — and `api-staging` is the
 * fixture where they DISAGREE: the parent still reads `Healthy` (Argo CD has not
 * re-checked it) while its children fold `Progressing`. The table must show the OWN
 * verdict, never present the roll-up as the registration's. IMMUTABLE SEED DATA: every
 * registration's sibling list clones its rows, and the staging registrations carry the
 * prod row back.
 */
const STAGING_SIBLINGS = {
  'web-staging': {
    name: 'web-staging',
    env: 'staging',
    destinationNamespace: 'web-staging',
    workloads: 1,
    repo: 'git.example/acme/web',
    sync: 'Synced',
    health: { source: 'bundle', fold: { worst: 'Healthy', worstCount: 1, total: 1, pinned: 0 } },
    argoHealth: 'Healthy',
  },
  'api-staging': {
    name: 'api-staging',
    env: 'staging',
    destinationNamespace: 'api-staging',
    workloads: 1,
    repo: 'git.example/acme/api',
    sync: 'OutOfSync',
    health: {
      source: 'bundle',
      fold: { worst: 'Progressing', worstCount: 1, total: 1, pinned: 0 },
    },
    // The disagreement (WI-1161): own `Healthy`, children `Progressing`.
    argoHealth: 'Healthy',
  },
} satisfies Record<string, AppListRow>;

const PROD_SIBLINGS = {
  'web-prod': {
    name: 'web-prod',
    env: 'production',
    destinationNamespace: 'web',
    workloads: 2,
    repo: 'git.example/acme/web',
    sync: 'Synced',
    health: { source: 'bundle', fold: { worst: 'Healthy', worstCount: 2, total: 2, pinned: 0 } },
    argoHealth: 'Healthy',
  },
  'api-prod': {
    name: 'api-prod',
    env: 'production',
    destinationNamespace: 'api',
    workloads: 3,
    repo: 'git.example/acme/api',
    sync: 'Synced',
    health: {
      source: 'bundle',
      fold: { worst: 'Degraded', worstCount: 1, total: 3, pinned: 0 },
    },
    argoHealth: 'Degraded',
  },
} satisfies Record<string, AppListRow>;

const REGISTRATIONS: Record<string, Record<string, DemoRegistration>> = {
  'prod-eu': {
    // Two workloads: no pick is a CHOOSER, a known pick descends (WI-1056's plan).
    'web-prod': {
      application: 'web',
      workloads: [
        { namespace: 'web', name: 'web' },
        { namespace: 'web', name: 'web-worker' },
      ],
      siblings: {
        siblings: 'listed',
        // The staging deployment of the same application: a real row with its own
        // environment, destination namespace, sync verdict and health — each cell the
        // demo cluster's own answer (WI-1161's multi-env facts).
        rows: [structuredClone(STAGING_SIBLINGS['web-staging'])],
      },
      // The whole-bundle overview (no pick, two workloads): both workloads share the
      // `web` namespace, so two namespace-scoped bulk reads answer every row.
      bundle: {
        bundle: 'read',
        namespace: 'web',
        crs: { read: 'listed' },
        pods: { read: 'listed' },
        rows: [
          {
            name: 'web',
            phase: 'Ready',
            image: 'ghcr.io/apprafter-demo/web:1.4.2',
            pods: { ready: 2, total: 2 },
          },
          {
            // The listed pod bucket matched nothing for this workload: a MEASURED
            // zero, never a denial (WI-1161's known-vs-denied line).
            name: 'web-worker',
            phase: 'Ready',
            image: 'ghcr.io/apprafter-demo/web-worker:2.0.1',
            pods: { ready: 0, total: 0 },
          },
        ],
      },
    },
    // Three workloads, same rule; the pods show a crash-looping container. This
    // registration also carries the WI-1120 readback facts: the revision it requests
    // beside the one Argo CD last synced, and its `api` workload CR pinned (below).
    'api-prod': {
      application: 'api',
      workloads: [
        { namespace: 'api', name: 'api' },
        { namespace: 'api', name: 'api-worker' },
        { namespace: 'api', name: 'api-cron' },
      ],
      siblings: {
        siblings: 'listed',
        rows: [structuredClone(STAGING_SIBLINGS['api-staging'])],
      },
      targetRevision: 'main',
      syncRevision: '1a2b3c4d5e6f70819a2b3c4d5e6f70819a2b3c4d',
      // The overview answers with what the namespace really holds: the api workload's
      // bucket is 1/2 (its second pod crash-loops), api-worker is scaled to nothing
      // here, and api-cron's CR writes no phase and reports no image yet — measured
      // absences, never invented words.
      bundle: {
        bundle: 'read',
        namespace: 'api',
        crs: { read: 'listed' },
        pods: { read: 'listed' },
        rows: [
          {
            name: 'api',
            phase: 'Ready',
            image: 'ghcr.io/apprafter-demo/api:live',
            pods: { ready: 1, total: 2 },
          },
          {
            name: 'api-worker',
            phase: 'Ready',
            image: 'ghcr.io/apprafter-demo/api-worker:5.1.0',
            pods: { ready: 0, total: 0 },
          },
          { name: 'api-cron', pods: { ready: 0, total: 0 } },
        ],
      },
    },
    // The legacy unlabelled registration, nothing synced: the drill-in answers
    // `not_synced` and the siblings answer `unlabelled` — no scope asked.
    'docs-prod': {
      application: null,
      workloads: [],
      siblings: { siblings: 'unlabelled' },
      // Nothing reported: the overview has no subject, and that is NOT a sync verdict.
      bundle: { bundle: 'no_workloads' },
    },
    // The staging deployments, reached by the sibling rows' exact clicks (they are not
    // rows of the demo LIST; their `row` is the fact the sibling table showed).
    'web-staging': {
      application: 'web',
      workloads: [{ namespace: 'web-staging', name: 'web' }],
      siblings: {
        siblings: 'listed',
        rows: [structuredClone(PROD_SIBLINGS['web-prod'])],
      },
      row: STAGING_SIBLINGS['web-staging'],
      project: 'apps',
      bundle: { bundle: 'not_requested' },
    },
    'api-staging': {
      application: 'api',
      workloads: [{ namespace: 'api-staging', name: 'api' }],
      siblings: {
        siblings: 'listed',
        rows: [structuredClone(PROD_SIBLINGS['api-prod'])],
      },
      row: STAGING_SIBLINGS['api-staging'],
      project: 'apps',
      // One workload, read exactly without a pick: the Detail plan — the overview is
      // not_requested and the drill-in carries the exact facts.
      bundle: { bundle: 'not_requested' },
    },
  },
};

/**
 * The demo pods per workload (WI-1057): what the drill-in's pod read listed, the
 * kubelet's own words, keyed by the EXACT registration + namespace + workload a pod
 * belongs to — so the staging deployments answer their own pods, never a prod
 * neighbour's. A workload this table does not name answers the honest EMPTY list —
 * the selector matched nothing, a fact, never a failure.
 */
const PODS: Record<string, PodFact[]> = {
  'prod-eu\u0000web\u0000web': [
    { name: 'web-7d9f', phase: 'Running', ready: 1, containers: 1, restarts: 0, waiting: null },
    { name: 'web-k2vm', phase: 'Running', ready: 1, containers: 1, restarts: 0, waiting: null },
  ],
  'prod-eu\u0000api\u0000api': [
    { name: 'api-5xq1', phase: 'Running', ready: 2, containers: 2, restarts: 0, waiting: null },
    {
      name: 'api-9zr4',
      phase: 'Running',
      ready: 0,
      containers: 2,
      restarts: 7,
      waiting: 'CrashLoopBackOff',
    },
  ],
  'prod-eu\u0000api-staging\u0000api': [
    { name: 'api-stg-9k2', phase: 'Running', ready: 1, containers: 1, restarts: 0, waiting: null },
    {
      name: 'api-stg-4tv8',
      phase: 'Pending',
      ready: 0,
      containers: 1,
      restarts: 0,
      waiting: 'ContainerCreating',
    },
    {
      name: 'api-stg-1mwr',
      phase: 'Pending',
      ready: 0,
      containers: 1,
      restarts: 0,
      waiting: 'ContainerCreating',
    },
  ],
};

/**
 * The drill-in's per-workload CR phases beyond the default (WI-1161's staging realism):
 * the exact registration + namespace + workload a CR belongs to, and the phase the demo
 * cluster wrote on it. A ref this table does not name answers the operator's usual
 * `Ready`. IMMUTABLE SEED DATA.
 */
const CR_PHASES: Record<string, string> = {
  'prod-eu\u0000api-staging\u0000api': 'Progressing',
  'prod-eu\u0000web-staging\u0000web': 'Ready',
};

/**
 * The drill-in's per-workload CR facts beyond the phase (WI-1120): the image-pin
 * annotation and the observed image facts, only where the demo records them — keyed by
 * the EXACT registration + namespace + workload the CR belongs to, so a staging
 * neighbour never inherits a prod fact. A workload this table does not name answers
 * exactly the old CR shape — absent facts unavailable, never "not pinned". IMMUTABLE
 * SEED DATA: it is never mutated — the Unpin wire's releases (WI-1123) live in each
 * install's own `pins` state, seeded from this table by exact target + namespace +
 * workload, so a fresh install starts pinned again and the unpin and the WI-1120
 * readback always read the same live facts.
 */
const CR_FACTS: Partial<Record<string, { pin?: ImagePin; image?: ImageStatus }>> = {
  'prod-eu\u0000api\u0000api': {
    pin: {
      pin: 'pinned',
      reference: 'ghcr.io/apprafter-demo/api@sha256:5f8a1c4e7b0d3f6a9c2e5b18d4f7a0c3e6b9d2f5',
    },
    image: {
      tag: 'ghcr.io/apprafter-demo/api:live',
      resolved: 'ghcr.io/apprafter-demo/api@sha256:5f8a1c4e7b0d3f6a9c2e5b18d4f7a0c3e6b9d2f5',
    },
  },
  // The measured-unpinned case (WI-1123): the CR fact the demo records so a
  // no-pin answer is MEASURED — `already_unpinned`, no handle — while a
  // workload with NO recorded fact stays unmeasured (never proof of a no-pin).
  'prod-eu\u0000api\u0000api-worker': {
    pin: { pin: 'not_pinned' },
  },
};

/**
 * One install's live pin state's exact address: target + namespace + workload,
 * so a release moves exactly one demo workload's fact and every other target
 * and child is untouched.
 */
const pinKey = (target: string, namespace: string, workload: string): string =>
  `${target}\u0000${namespace}\u0000${workload}`;

/** Each install's live pin state, seeded fresh from the immutable table. */
const seedPins = (): Map<string, ImagePin> => {
  const pins = new Map<string, ImagePin>();
  for (const [target, registrations] of Object.entries(REGISTRATIONS)) {
    for (const registration of Object.values(registrations)) {
      for (const ref of registration.workloads) {
        if (ref.namespace === null) continue;
        const facts = CR_FACTS[`${target}\u0000${ref.namespace}\u0000${ref.name}`];
        if (facts?.pin !== undefined) {
          pins.set(pinKey(target, ref.namespace, ref.name), structuredClone(facts.pin));
        }
      }
    }
  }
  return pins;
};

/** The drill-in's WI-1160 demo facts, per workload name: the Services the operator
 *  renders, the ResourceClaims the application itself owns, and the secret bindings its
 *  CR declares — names only, no value anywhere (the demo never fetches a Secret). A
 *  workload missing from a table answers the measured-empty fact, not absence. */
const WORKLOAD_SERVICES: Record<string, ServiceFacts> = {
  web: {
    kind: 'listed',
    services: [{ name: 'web', type: 'ClusterIP', clusterIp: '10.43.12.7', ports: ['8080/TCP'] }],
  },
  api: {
    kind: 'listed',
    services: [{ name: 'api', type: 'ClusterIP', clusterIp: '10.43.9.4', ports: ['9000/TCP'] }],
  },
};

const WORKLOAD_CLAIMS: Record<string, ClaimFacts> = {
  web: {
    kind: 'listed',
    claims: [
      {
        name: 'web-db',
        provider: 'pg',
        ready: true,
        scheduled: true,
        notReady: null,
        advisories: [],
        reconcileTimeout: null,
        secretRef: 'web-db-conn',
        backing: null,
        size: '5.0 GB / 10 GB (50%)',
      },
    ],
  },
  api: {
    kind: 'listed',
    claims: [
      {
        name: 'api-cache',
        provider: null,
        ready: null,
        scheduled: false,
        notReady: null,
        advisories: [
          {
            type: 'JetstreamBudget',
            message: 'budget 80% used; reduce consumers',
          },
        ],
        reconcileTimeout: {
          state: 'active',
          at: '2026-11-30T09:00:00Z',
          deadline_secs: 300,
        },
        secretRef: null,
        backing: null,
        size: null,
      },
    ],
  },
};

const WORKLOAD_SECRET_REFS: Record<string, SecretRefFact[]> = {
  web: [{ env: 'DATABASE_URL', secret: 'web-db-conn', key: 'url', scope: 'base' }],
  api: [
    { env: 'CACHE_KEY', secret: 'api-cache-secret', key: 'redis-key', scope: 'base' },
    { env: 'STRIPE_KEY', secret: 'stripe', key: 'secret_key', scope: 'prod' },
  ],
};

/** The drill-in's two child reads for one known workload ref (WI-1056's shape). The
 * CR's pin fact is THIS install's live one (WI-1123), never the immutable seed. The
 * WI-1160 resource facts ride beside them, per the demo tables above. */
const workloadDetail = (
  target: string,
  ref: WorkloadRef,
  pins: Map<string, ImagePin>,
): WorkloadDetail => {
  const facts = CR_FACTS[`${target}\u0000${ref.namespace ?? ''}\u0000${ref.name}`] ?? {};
  const pin =
    ref.namespace === null ? undefined : pins.get(pinKey(target, ref.namespace, ref.name));
  return {
    workload: structuredClone(ref),
    cr: {
      cr: 'found',
      // The CR's own phase, per exact registration: the staging deployments are
      // mid-rollout where their sibling rows say so — never a hardcoded verdict.
      phase: CR_PHASES[`${target}\u0000${ref.namespace ?? ''}\u0000${ref.name}`] ?? 'Ready',
      ...(pin !== undefined && { pin }),
      ...(facts.image !== undefined && { image: facts.image }),
    },
    pods: { kind: 'listed', pods: structuredClone(PODS[podsKey(target, ref)] ?? []) },
    // An ordinary demo answer: measured rows (or the measured-empty fact), never the
    // OLDER answer's shape — the fields are what a live read carries now.
    services:
      WORKLOAD_SERVICES[ref.name] ?? ({ kind: 'listed', services: [] } satisfies ServiceFacts),
    claims: WORKLOAD_CLAIMS[ref.name] ?? ({ kind: 'listed', claims: [] } satisfies ClaimFacts),
    secretRefs: WORKLOAD_SECRET_REFS[ref.name] ?? [],
  };
};

/** The pods table's exact address: the registration + namespace + workload a read named. */
const podsKey = (target: string, ref: WorkloadRef): string =>
  `${target}\u0000${ref.namespace ?? ''}\u0000${ref.name}`;

/**
 * The read's whole typed answer for one selector triple (WI-1057): the pick is the
 * asked workload name, else the bundle's unique workload; a chooser, an unknown
 * pick and an unsynced bundle issue NO child read — Core's own plan, mirrored
 * typed. Everything is cloned: a caller cannot mutate the demo tables.
 */
const registrationAnswer = (
  target: string,
  registration: string,
  workload: string | null,
  scope: { project: string; allProjects: boolean; allManaged: boolean },
  pins: Map<string, ImagePin>,
): NamedRegistration => {
  const demo = REGISTRATIONS[target]?.[registration];
  const demoRow =
    APP_ROWS[target]?.find((candidate) => candidate.name === registration) ?? demo?.row;
  if (demo === undefined || demoRow === undefined) {
    // WI-1158: a wider-scope row the scope surfaces answers its own read-only
    // details — the typed facts, `operationsEligible` false, no child reads, and an
    // unlabelled raw app has no sibling scope at all. Outside the scope's
    // visibility: the typed `missing`, never another scope's rows.
    const extra =
      target === 'prod-eu' ? WIDER_ROWS.find((e) => e.row.name === registration) : undefined;
    const inProject = extra !== undefined && (scope.allProjects || scope.project === extra.project);
    const visible =
      extra !== undefined && (extra.project === 'apps' ? scope.allManaged && inProject : inProject);
    if (extra === undefined || !visible) return { registration: 'missing' };
    const application =
      extra.managed && extra.row.name !== null ? extra.row.name.replace(/-prod$/, '') : null;
    return {
      registration: 'found',
      status: {
        row: structuredClone(extra.row),
        application,
        workloads: [],
        operationsEligible: false,
        siblings:
          application === null ? { siblings: 'unlabelled' } : { siblings: 'listed', rows: [] },
        selected: { selected: 'not_asked', why: { why: 'not_synced' } },
      },
    };
  }
  // The base demo registrations are managed `apps` rows: visible under the default
  // scope and every-projects, invisible to a custom project's drill-in — the same
  // allow-list the list walks.
  if (!(scope.allProjects || scope.project === 'apps')) return { registration: 'missing' };
  const names = demo.workloads.map((ref) => ref.name);
  const solo = names.length === 1 ? names[0] : undefined;
  const picked = workload ?? solo ?? null;
  // The overview rides the SAME plan decision Core makes (WI-1161): the two namespace
  // bulk reads answer a whole-bundle ask only (no pick, more than one workload); an
  // exact pick or a single workload read exactly is `not_requested` — no bulk facts, no
  // wider permission — and nothing reported is `no_workloads`, never a sync verdict.
  const bundle: BundleSummary | undefined =
    demo.bundle === undefined
      ? undefined
      : names.length === 0
        ? { bundle: 'no_workloads' }
        : workload !== null || names.length === 1
          ? { bundle: 'not_requested' }
          : structuredClone(demo.bundle);
  let selected: SelectedWorkload;
  if (picked === null) {
    selected =
      names.length === 0
        ? { selected: 'not_asked', why: { why: 'not_synced' } }
        : { selected: 'not_asked', why: { why: 'choose_workload', available: names } };
  } else {
    const ref = demo.workloads.find((candidate) => candidate.name === picked);
    selected =
      ref === undefined
        ? {
            selected: 'not_asked',
            why: { why: 'unknown_workload', asked: picked, available: names },
          }
        : { selected: 'read', detail: workloadDetail(target, ref, pins) };
  }
  return {
    registration: 'found',
    status: {
      row: structuredClone(demoRow),
      application: demo.application,
      workloads: structuredClone(demo.workloads),
      // WI-1158: a managed `apps` registration answers to the default visibility —
      // the row's eligibility to use the existing operations, whatever read scope
      // surfaced it.
      operationsEligible: true,
      siblings: structuredClone(demo.siblings),
      // The WI-1120 readback's revision facts, carried only where the demo records them —
      // the registrations without keep the exact old answer shape.
      ...(demo.targetRevision !== undefined && { targetRevision: demo.targetRevision }),
      ...(demo.syncRevision !== undefined && { syncRevision: demo.syncRevision }),
      // The exact read's enforced AppProject (WI-1157), where the demo records one.
      ...(demo.project !== undefined && { project: demo.project }),
      // The overview (WI-1161), under the same plan gating Core runs — absent only on
      // an answer predating the fact.
      ...(bundle !== undefined && { bundle }),
      selected,
    },
  };
};

/**
 * The app status read's selectors as Rust reads them (WI-1057): a registration the
 * command will run with is REQUIRED — a shape without one, or with a mistyped
 * workload pick, is refused as its arguments, before any read exists (no trace
 * entry, no pending id, nothing reserved — the native dispatch reserves the same
 * shape). A name that is present but blank is a SHAPE the command runs: Core
 * trims and answers the typed `missing`, so the mock does too. The pick present
 * is a workload's name or null, never a number.
 */
const appStatusSelectors = (
  args: unknown,
): { registration: string; workload: string | null } | { invalid: string } => {
  const { registration, workload } = (args ?? {}) as {
    registration?: unknown;
    workload?: unknown;
  };
  if (typeof registration !== 'string') {
    return { invalid: 'invalid args "registration": a registration name is required' };
  }
  if (workload !== undefined && workload !== null && typeof workload !== 'string') {
    return { invalid: 'invalid args "workload": a workload name or null is required' };
  }
  return { registration, workload: typeof workload === 'string' ? workload : null };
};

/**
 * The Applications reads' READ scope as Rust reads it (WI-1158): every selector is
 * OPTIONAL — an omitted one is Rust's default, exactly the old wire shape — and a
 * present one is typed (`project` a name, `allProjects`/`allManaged` booleans). The
 * canonical form mirrors Rust's `AppListScope::new`: the project is trimmed, a blank
 * project is the default `apps`, and while `allProjects` drops the filter the project
 * it ignores is pinned to the default — one spelling per visibility, one coalescing
 * identity, never a cached answer crossing scopes.
 */
const appListScopeOf = (
  args: unknown,
): { project: string; allProjects: boolean; allManaged: boolean } | { invalid: string } => {
  const { project, allProjects, allManaged } = (args ?? {}) as {
    project?: unknown;
    allProjects?: unknown;
    allManaged?: unknown;
  };
  if (project !== undefined && typeof project !== 'string') {
    return { invalid: 'invalid args "project": an AppProject name or nothing is required' };
  }
  if (allProjects !== undefined && typeof allProjects !== 'boolean') {
    return { invalid: 'invalid args "allProjects": an all-projects flag or nothing is required' };
  }
  if (allManaged !== undefined && typeof allManaged !== 'boolean') {
    return {
      invalid: 'invalid args "allManaged": an include-unmanaged flag or nothing is required',
    };
  }
  const allProjectsOn = allProjects ?? false;
  const trimmed = typeof project === 'string' ? project.trim() : '';
  return {
    project: allProjectsOn || trimmed === '' ? 'apps' : trimmed,
    allProjects: allProjectsOn,
    allManaged: allManaged ?? false,
  };
};

/**
 * The D.7 Approvals demo's list (WI-1180): what one `migration_plans` read answers
 * for the named target — every plan in every namespace, every phase, in cluster
 * order. `prod-eu` carries the acceptance case: TWO EQUAL NAMES in different
 * namespaces (`shop/shop-1` waiting destructive, `other/shop-1` waiting breaking)
 * beside a decided platform plan, because the list is the whole truth the CLI's
 * `migration list` prints. Any other target answers the reached empty list.
 */
const planRowsFor = (
  target: string,
  planPhases: ReadonlyMap<string, string | null>,
): MigrationPlanRow[] => {
  if (target !== 'prod-eu') return [];
  return [
    {
      namespace: 'shop',
      name: 'shop-1',
      scope: 'app',
      classification: 'destructive',
      phase: planPhases.get(migrationPlanKey(target, 'shop', 'shop-1')) ?? 'pending-approval',
    },
    {
      namespace: 'other',
      name: 'shop-1',
      scope: 'app',
      classification: 'breaking',
      phase: planPhases.get(migrationPlanKey(target, 'other', 'shop-1')) ?? 'pending-approval',
    },
    {
      namespace: 'apprafter-system',
      name: 'platform-bump',
      scope: 'platform',
      classification: 'requires-restart',
      phase:
        planPhases.get(migrationPlanKey(target, 'apprafter-system', 'platform-bump')) ??
        'completed',
    },
  ];
};

/**
 * The D.7 Approvals demo's exact plans (WI-1180): what one `migration_plan` read
 * answers for the exact address it was given — the detail typed whole, or
 * `missing` for an address the demo does not hold (a reached report, never an
 * error). The two equal names answer DIFFERENT facts: `shop/shop-1` is the full
 * 2.16b-shape plan (hash, the whole ordered change set with an explicit null and
 * an omitted half, steps), `other/shop-1` is the legacy shape (no hash — warned,
 * never a match; no steps; its own classification) — so a consumer that received
 * either can tell them apart.
 */
const planAnswerFor = (
  target: string,
  namespace: string,
  name: string,
  planPhases: ReadonlyMap<string, string | null>,
): NamedPlan => {
  if (target !== 'prod-eu') return { plan: 'missing' };
  const currentPhase = planPhases.get(migrationPlanKey(target, namespace, name));
  if (namespace === 'shop' && name === 'shop-1') {
    const phase = currentPhase === undefined ? 'pending-approval' : currentPhase;
    const detail: MigrationPlanDetail = {
      namespace: 'shop',
      name: 'shop-1',
      created: '2026-10-16T09:00:00Z',
      phase,
      approvedAt: phase === 'approved' ? '2026-10-16T09:05:00Z' : null,
      approvedBy: phase === 'approved' ? 'desktop-owner' : null,
      scope: {
        scopeType: 'application',
        application: { name: 'parser', namespace: 'default', environment: 'prod' },
        components: [],
        sourceCredential: null,
      },
      trigger: {
        triggerType: 'needs-removal',
        field: 'needs.pg',
        from: { tier: 'integrated' },
        to: null,
        approvedSpecHash: 'sha256:abc123',
      },
      risks: {
        classification: 'data-migration',
        classifications: ['data-migration', 'requires-restart'],
        estimatedDowntime: null,
        dataVolume: null,
        reversible: false,
        requiresFullBackup: true,
      },
      changes: [
        {
          changeType: 'needs-removal',
          field: 'needs.pg',
          classification: 'data-migration',
          severity: 3,
          from: { tier: 'integrated' },
          to: null,
        },
        {
          changeType: 'scale-to-zero',
          field: 'replicas',
          classification: 'requires-restart',
          severity: 1,
          from: 2,
          to: 0,
        },
        {
          changeType: 'env-reference-removal',
          field: 'env.DATABASE_URL',
          classification: 'security-boundary',
          severity: 4,
          from: 'secret: pg/uri',
          to: false,
        },
        {
          // The omitted half: the object carries no `from` here — the value
          // distinction the page must keep honest.
          changeType: 'env-add',
          field: 'env.NEW',
          classification: 'safe',
          severity: 0,
          to: 'claim.pg.uri',
        },
      ],
      planSteps: [
        {
          step: 1,
          action: 'Snapshot source DB to S3',
          estimatedDuration: '2m',
          reversible: true,
        },
        { step: 2, action: 'Drop the claim', estimatedDuration: null, reversible: false },
      ],
      approvers: [],
    };
    return { plan: 'found', detail };
  }
  if (namespace === 'other' && name === 'shop-1') {
    const phase = currentPhase === undefined ? 'pending-approval' : currentPhase;
    const detail: MigrationPlanDetail = {
      namespace: 'other',
      name: 'shop-1',
      created: '2026-10-16T10:00:00Z',
      phase,
      approvedAt: phase === 'approved' ? '2026-10-16T10:05:00Z' : null,
      approvedBy: phase === 'approved' ? 'desktop-owner' : null,
      scope: {
        scopeType: 'application',
        application: { name: 'parser', namespace: 'default', environment: 'dev' },
        components: [],
        sourceCredential: null,
      },
      trigger: {
        triggerType: 'destructive-field',
        field: 'replicas',
        from: 2,
        to: 0,
        approvedSpecHash: null,
      },
      risks: {
        classification: 'breaking',
        classifications: [],
        estimatedDowntime: null,
        dataVolume: null,
        reversible: null,
        requiresFullBackup: null,
      },
      changes: [
        {
          changeType: 'scale-to-zero',
          field: 'replicas',
          classification: 'breaking',
          severity: 2,
          from: 2,
          to: 0,
        },
      ],
      planSteps: [],
      approvers: [],
    };
    return { plan: 'found', detail };
  }
  if (
    namespace === 'apprafter-system' &&
    ((name === 'platform-bump' &&
      (currentPhase === 'pending-approval' || currentPhase === 'rejected')) ||
      name === 'platform-pending')
  ) {
    const phase = currentPhase === undefined ? 'pending-approval' : currentPhase;
    const detail: MigrationPlanDetail = {
      namespace: 'apprafter-system',
      name,
      created: '2026-10-16T09:30:00Z',
      phase,
      approvedAt: null,
      approvedBy: null,
      scope: {
        scopeType: 'platform',
        application: null,
        components: ['cilium', 'cert-manager'],
        sourceCredential: null,
      },
      trigger: {
        triggerType: 'platform-upgrade',
        field: 'spec.version',
        from: '0.2.1',
        to: '0.2.2',
        approvedSpecHash: 'sha256:plat123',
      },
      risks: {
        classification: 'requires-restart',
        classifications: ['requires-restart'],
        estimatedDowntime: '1m',
        dataVolume: null,
        reversible: true,
        requiresFullBackup: false,
      },
      changes: [
        {
          changeType: 'version-bump',
          field: 'spec.version',
          classification: 'requires-restart',
          severity: 2,
          from: '0.2.1',
          to: '0.2.2',
        },
      ],
      planSteps: [
        {
          step: 1,
          action: 'Drain node and roll platform components',
          estimatedDuration: '2m',
          reversible: true,
        },
      ],
      approvers: [],
    };
    return { plan: 'found', detail };
  }
  if (namespace === 'apprafter-system' && name === 'app-in-system') {
    const phase = currentPhase === undefined ? 'pending-approval' : currentPhase;
    const detail: MigrationPlanDetail = {
      namespace: 'apprafter-system',
      name: 'app-in-system',
      created: '2026-10-16T09:45:00Z',
      phase,
      approvedAt: null,
      approvedBy: null,
      scope: {
        scopeType: 'application',
        application: { name: 'shop', namespace: 'shop', environment: 'prod' },
        components: [],
        sourceCredential: null,
      },
      trigger: {
        triggerType: 'destructive-field',
        field: 'replicas',
        from: 2,
        to: 0,
        approvedSpecHash: 'sha256:appsys123',
      },
      risks: {
        classification: 'breaking',
        classifications: ['breaking'],
        estimatedDowntime: null,
        dataVolume: null,
        reversible: false,
        requiresFullBackup: false,
      },
      changes: [
        {
          changeType: 'scale-to-zero',
          field: 'replicas',
          classification: 'breaking',
          severity: 3,
          from: 2,
          to: 0,
        },
      ],
      planSteps: [],
      approvers: [],
    };
    return { plan: 'found', detail };
  }
  return { plan: 'missing' };
};

/** The exact plan read's arguments as Rust reads them (WI-1180): the target, the
 *  exact namespace and the exact name are ALL required — a shape without one is
 *  refused as its arguments, before any read exists (no trace, no pending id,
 *  nothing reserved — the native dispatch reserves the same shape). */
const planArgsOf = (
  args: unknown,
): { target: string; namespace: string; name: string; readId: number } | { invalid: string } => {
  const parsed = readArgs(args);
  if ('invalid' in parsed) return parsed;
  const { namespace, name } = (args ?? {}) as { namespace?: unknown; name?: unknown };
  if (typeof namespace !== 'string' || namespace === '') {
    return { invalid: 'invalid args "namespace": a namespace is required' };
  }
  if (typeof name !== 'string' || name === '') {
    return { invalid: 'invalid args "name": a plan name is required' };
  }
  return { ...parsed, namespace, name };
};

/**
 * The Add-source inspection's arguments as Rust reads them (WI-1081): the chosen
 * folder is REQUIRED — a shape without one, or with a mistyped folder or remote,
 * is refused as its arguments, before any read exists (no trace entry, no
 * pending id, nothing reserved — the native dispatch reserves the same shape).
 * The remote, when present, is a remote's name or null (Rust's `origin` default),
 * and the read id is a JS-safe non-negative integer.
 */
const addSourceArgsOf = (
  args: unknown,
): { path: string; remote: string | null; readId: number } | { invalid: string } => {
  const { path, remote, readId } = (args ?? {}) as {
    path?: unknown;
    remote?: unknown;
    readId?: unknown;
  };
  if (typeof path !== 'string' || path.length === 0) {
    return { invalid: 'invalid args "path": a chosen folder is required' };
  }
  if (remote !== undefined && remote !== null && typeof remote !== 'string') {
    return { invalid: 'invalid args "remote": a remote name or null is required' };
  }
  if (typeof readId !== 'number' || !Number.isSafeInteger(readId) || readId < 0) {
    return { invalid: 'invalid args "readId": a JS-safe non-negative integer is required' };
  }
  return {
    path,
    remote: typeof remote === 'string' ? remote : null,
    readId,
  };
};

/**
 * The demo checkout's inspection answer (WI-1081), as Rust's real read answers:
 * the two halves side by side and never folded. The demo folder (`…/landing`)
 * holds a git checkout with a clean origin and a valid manifest, so both halves
 * carry facts. The scope-aware partials answer the OTHER honest shapes: `…/no-cue`
 * has no cue tool (the Git facts stand, the manifest half says its own typed
 * `no_cue` — never a verdict about the manifest), and `…/no-git` is an empty
 * folder with cue available (the typed `no_git` beside the manifest's own
 * `missing` — the one verdict a client may offer a scaffold on).
 */
const addSourceAnswer = (path: string): AddSourceRead => {
  const git: AddSourceRead['git'] = path.endsWith('/no-git')
    ? { unavailable: { kind: 'no_git' } }
    : {
        suggestion: {
          repoUrl: 'https://git.example/acme/landing',
          name: 'landing',
          revision: 'main',
          detachedHead: false,
          relativePath: '/',
        },
      };
  const manifest: AddSourceRead['manifest'] = path.endsWith('/no-cue')
    ? { unavailable: { kind: 'no_cue' } }
    : path.endsWith('/no-git')
      ? { read: { kind: 'missing' } }
      : {
          read: {
            kind: 'facts',
            namespace: 'web',
            environments: ['prod', 'staging'],
          },
        };
  return { git, manifest };
};

/**
 * The hints read's arguments as Rust reads them (WI-1163): the named target
 * is REQUIRED — a shape without one, or with a mistyped target or id, is
 * refused as its arguments, before any read exists (no trace entry, no
 * pending id — the native dispatch reserves the same shape). The read id is
 * a JS-safe non-negative integer.
 */
const hintsArgsOf = (args: unknown): { target: string; readId: number } | { invalid: string } => {
  const { target, readId } = (args ?? {}) as { target?: unknown; readId?: unknown };
  if (typeof target !== 'string' || target.length === 0) {
    return { invalid: 'invalid args "target": a named target is required' };
  }
  if (typeof readId !== 'number' || !Number.isSafeInteger(readId) || readId < 0) {
    return { invalid: 'invalid args "readId": a JS-safe non-negative integer is required' };
  }
  return { target, readId };
};

/**
 * The demo cluster's hints answer (WI-1163), as Rust's real read answers: the
 * namespaces the demo cluster lists (the Overview's own cluster namespaces),
 * beside the PlatformStack's honest unset default — the demo stack declares
 * none, so nothing is suggested for the environment. Best-effort facts only:
 * the form edits and reviews exactly as before with or without them.
 */
const hintsAnswer = (target: string): AddHints => ({
  defaultEnvironment: { defaultEnvironment: 'unset' },
  namespaces: {
    namespaces: 'listed',
    names: target === '' ? [] : ['apprafter', 'default', 'skunkworks'],
  },
});

/**
 * The Validate read's arguments as Rust reads them (WI-1131): the selected
 * source is REQUIRED — a shape without one, or with a mistyped selection or
 * id, is refused as its arguments, before any read exists (no trace entry,
 * no pending id, nothing reserved — the native dispatch reserves the same
 * shape). The read id is a JS-safe non-negative integer.
 */
const validateArgsOf = (args: unknown): { path: string; readId: number } | { invalid: string } => {
  const { path, readId } = (args ?? {}) as { path?: unknown; readId?: unknown };
  if (typeof path !== 'string' || path.length === 0) {
    return { invalid: 'invalid args "path": a selected source is required' };
  }
  if (typeof readId !== 'number' || !Number.isSafeInteger(readId) || readId < 0) {
    return { invalid: 'invalid args "readId": a JS-safe non-negative integer is required' };
  }
  return { path, readId };
};

/**
 * The demo selection's validation answer (WI-1131), as Rust's real door
 * answers: the whole typed verdict, never a reach or a receipt beside it.
 * The demo folder (`…/landing`) is a valid project package with one
 * workload; the scope-aware partials answer the OTHER honest shapes:
 * `…/broken` is a present selection the vet refused (the exact diagnostic,
 * verbatim, no verdict of a different kind), and `…/empty` is a folder that
 * holds nothing manifest-like (`missing` — the scaffold-shaped verdict).
 */
const validateAnswer = (path: string): SelectedValidation => {
  if (path.endsWith('/broken')) {
    return {
      kind: 'invalid',
      scope: { kind: 'single_file', files: ['landing.cue'] },
      findings: ['landing.cue:4:5: field replicas does not exist'],
    };
  }
  if (path.endsWith('/empty')) {
    return { kind: 'missing' };
  }
  return {
    kind: 'valid',
    scope: { kind: 'project_package', files: ['apprafter.cue', 'environments.cue'] },
    roster: [
      {
        key: 'landing',
        name: 'landing',
        namespace: 'web',
        environment: 'prod',
        environments: ['dev', 'prod'],
      },
    ],
  };
};

/**
 * The application-logs operation (WI-1065), over the EXISTING operation engine: the
 * demo cluster's facts composed as the typed wire answers Rust's operation moves, the
 * run through `engine.startRead` — the page follows the OpId (`opSubscribe`) and stops
 * it (`opCancel`), a lock cancels it. The arguments are the validation boundary, as
 * Rust's parser is: a target or registration that is missing or not a name, a follow
 * that is not a boolean, or a tail that is not a number is refused as its arguments,
 * before any operation exists. What a well-formed start then answers:
 *
 * - a target the store does not hold ANSWERS an OpId, and that operation fails with
 *   the store's own refusal on its lifecycle (as `op_start_node_status` does);
 * - a registration the demo table does not hold is the completed typed no-launch
 *   answer — `logs: refused`, `why: missing` — no events, no invented child;
 * - a finite read streams one line per stream, then ends completed with the typed
 *   `ran`/`exited 0` and the per-stream counts; `--tail=0` honestly streams nothing
 *   and is still `ran` with zero counts — never the refusal's shape;
 * - a follow streams its lines and STAYS RUNNING until the page's `op_cancel` or a
 *   lock ends it cancelled — the run is held (a follow never ends but by a stop),
 *   exactly the terminal Rust's operation reaches.
 */
const appLogsArgsOf = (
  args: unknown,
):
  | {
      target: string;
      registration: string;
      workload: string | null;
      pod: string | null;
      follow: boolean;
      tail: number;
      container: string | null;
    }
  | { invalid: string } => {
  const a = (args ?? {}) as {
    target?: unknown;
    registration?: unknown;
    workload?: unknown;
    pod?: unknown;
    follow?: unknown;
    tail?: unknown;
    container?: unknown;
  };
  if (typeof a.target !== 'string' || a.target.length === 0) {
    return { invalid: 'invalid args "target": a named target is required' };
  }
  if (typeof a.registration !== 'string') {
    return { invalid: 'invalid args "registration": a registration name is required' };
  }
  for (const [name, value] of [
    ['workload', a.workload],
    ['pod', a.pod],
    ['container', a.container],
  ] as const) {
    if (value !== undefined && value !== null && typeof value !== 'string') {
      return { invalid: `invalid args "${name}": a name or null is required` };
    }
  }
  if (typeof a.follow !== 'boolean') {
    return { invalid: 'invalid args "follow": a boolean is required' };
  }
  if (typeof a.tail !== 'number' || !Number.isFinite(a.tail)) {
    return { invalid: 'invalid args "tail": a number is required' };
  }
  return {
    target: a.target,
    registration: a.registration,
    workload: typeof a.workload === 'string' ? a.workload : null,
    pod: typeof a.pod === 'string' ? a.pod : null,
    follow: a.follow,
    tail: a.tail,
    container: typeof a.container === 'string' ? a.container : null,
  };
};

/**
 * The app-open start's arguments (WI-1070), validated as the wire carries
 * them: the target and registration are the command's identity, the workload
 * pick and both port overrides are a name or `null`, the unhealthy
 * acknowledgment is the typed sync/health pair or `null`, and the browser
 * choice is a boolean or omitted. Nothing else is the command's shape.
 */
const appOpenArgsOf = (
  args: unknown,
):
  | {
      target: string;
      registration: string;
      workload: string | null;
      containerPort: number | null;
      localPort: number | null;
      ack: { sync: string | null; health: string | null } | null;
      openBrowser: boolean;
    }
  | { invalid: string } => {
  const a = (args ?? {}) as {
    target?: unknown;
    registration?: unknown;
    workload?: unknown;
    containerPort?: unknown;
    localPort?: unknown;
    ack?: unknown;
    openBrowser?: unknown;
  };
  if (typeof a.target !== 'string' || a.target.length === 0) {
    return { invalid: 'invalid args "target": a named target is required' };
  }
  if (typeof a.registration !== 'string') {
    return { invalid: 'invalid args "registration": a registration name is required' };
  }
  if (a.workload !== undefined && a.workload !== null && typeof a.workload !== 'string') {
    return { invalid: 'invalid args "workload": a name or null is required' };
  }
  for (const [name, value] of [
    ['containerPort', a.containerPort],
    ['localPort', a.localPort],
  ] as const) {
    if (
      value !== undefined &&
      value !== null &&
      (typeof value !== 'number' || !Number.isInteger(value) || value < 0 || value > 65535)
    ) {
      return { invalid: `invalid args "${name}": a port or null is required` };
    }
  }
  let ack: { sync: string | null; health: string | null } | null = null;
  if (a.ack !== undefined && a.ack !== null) {
    const raw = a.ack as { sync?: unknown; health?: unknown };
    const part = (value: unknown): value is string | null =>
      value === null || typeof value === 'string';
    if (typeof raw !== 'object' || !part(raw.sync) || !part(raw.health)) {
      return { invalid: 'invalid args "ack": the typed sync/health pair or null is required' };
    }
    ack = { sync: raw.sync, health: raw.health };
  }
  if (a.openBrowser !== undefined && typeof a.openBrowser !== 'boolean') {
    return { invalid: 'invalid args "openBrowser": a boolean is required' };
  }
  return {
    target: a.target,
    registration: a.registration,
    workload: typeof a.workload === 'string' ? a.workload : null,
    containerPort: typeof a.containerPort === 'number' ? a.containerPort : null,
    localPort: typeof a.localPort === 'number' ? a.localPort : null,
    ack,
    openBrowser: a.openBrowser === true,
  };
};

/**
 * The Add wizard's registration form, as the wire carries it (WI-1085): the
 * invoke payload is exactly `{ args: <the form> }`, and the form's fields are
 * the typed editable set. The arguments are the validation boundary, as Rust's
 * parser is: a missing or mistyped field is refused as its arguments before any
 * operation exists. `skipGitCheck` is omitted on the wire whenever the page
 * omits it — Rust's `#[serde(default)]` answers false, and so does the mock.
 * The SEMANTIC gate (a remote no cluster Application may carry, an option-
 * shaped or empty field) stays Rust's: the demo answers only well-formed
 * shapes, never a fabricated verdict.
 */
const appAddArgsOf = (
  args: unknown,
):
  | {
      args: {
        target: string;
        repoUrl: string;
        revision: string;
        directory: string;
        logicalName: string;
        project: string;
        namespace: string;
        env: string | null;
        gate: 'present' | 'confirmed';
        skipGitCheck: boolean;
      };
    }
  | { invalid: string } => {
  const a = (args ?? {}) as { args?: unknown };
  if (typeof a.args !== 'object' || a.args === null) {
    return { invalid: 'invalid args "args": the registration form is required' };
  }
  const f = a.args as Record<string, unknown>;
  const text = (name: string): string | null => {
    const value = f[name];
    return typeof value === 'string' ? value : null;
  };
  if ((text('target') ?? '').length === 0) {
    return { invalid: 'invalid args "args.target": a named target is required' };
  }
  for (const name of ['repoUrl', 'revision', 'directory', 'logicalName', 'project', 'namespace']) {
    if (text(name) === null) {
      return { invalid: `invalid args "args.${name}": a string is required` };
    }
  }
  if (f.env !== undefined && f.env !== null && typeof f.env !== 'string') {
    return { invalid: 'invalid args "args.env": a name or null is required' };
  }
  if (f.gate !== 'present' && f.gate !== 'confirmed') {
    return { invalid: 'invalid args "args.gate": "present" or "confirmed" is required' };
  }
  if (f.skipGitCheck !== undefined && typeof f.skipGitCheck !== 'boolean') {
    return { invalid: 'invalid args "args.skipGitCheck": a boolean is required' };
  }
  return {
    args: {
      target: f.target as string,
      repoUrl: f.repoUrl as string,
      revision: f.revision as string,
      directory: f.directory as string,
      logicalName: f.logicalName as string,
      project: f.project as string,
      namespace: f.namespace as string,
      env: typeof f.env === 'string' ? f.env : null,
      gate: f.gate,
      skipGitCheck: f.skipGitCheck === true,
    },
  };
};

/**
 * The Remove wire (WI-1099), the validation boundary as Rust's serde is: the
 * four user-facing choices only — an unknown field is refused
 * (`deny_unknown_fields`), and the retention choice is REQUIRED, never
 * defaulted (an omitted `keepData` is a refused argument, not a silent
 * cascade).
 */
const appRemoveArgsOf = (
  args: unknown,
):
  | {
      args: {
        target: string;
        registration: string;
        scope: 'this_registration' | 'logical_group';
        keepData: boolean;
      };
    }
  | { invalid: string } => {
  const a = (args ?? {}) as { args?: unknown };
  if (typeof a.args !== 'object' || a.args === null) {
    return { invalid: 'invalid args "args": the remove form is required' };
  }
  const f = a.args as Record<string, unknown>;
  const extra = Object.keys(f).filter(
    (key) => !['target', 'registration', 'scope', 'keepData'].includes(key),
  );
  if (extra.length > 0) {
    return { invalid: `invalid args "args.${extra[0]}": an unknown field` };
  }
  if (typeof f.target !== 'string' || f.target.length === 0) {
    return { invalid: 'invalid args "args.target": a named target is required' };
  }
  if (typeof f.registration !== 'string' || f.registration.length === 0) {
    return {
      invalid: 'invalid args "args.registration": the selected registration is required',
    };
  }
  if (f.scope !== 'this_registration' && f.scope !== 'logical_group') {
    return {
      invalid: 'invalid args "args.scope": "this_registration" or "logical_group" is required',
    };
  }
  if (typeof f.keepData !== 'boolean') {
    return {
      invalid: 'invalid args "args.keepData": the retention choice is required (a boolean)',
    };
  }
  return {
    args: {
      target: f.target,
      registration: f.registration,
      scope: f.scope,
      keepData: f.keepData,
    },
  };
};

/**
 * The Restart wire (WI-1110), the validation boundary as Rust's serde is:
 * the three user-facing choices only — an unknown field is refused
 * (`deny_unknown_fields`), and the REQUIRED every-vs-one scope is never
 * defaulted. The scope variant is closed exactly as serde closes it: the
 * tag must be exactly `every` or `one`, `every` is EMPTY (a `workload`
 * riding it is refused — foreign data cannot widen a restart), and `one`
 * requires exactly its workload.
 */
const appRestartArgsOf = (
  args: unknown,
):
  | { args: { target: string; registration: string; scope: AppRestartScope } }
  | { invalid: string } => {
  const a = (args ?? {}) as { args?: unknown };
  if (typeof a.args !== 'object' || a.args === null) {
    return { invalid: 'invalid args "args": the restart form is required' };
  }
  const f = a.args as Record<string, unknown>;
  const extra = Object.keys(f).filter((key) => !['target', 'registration', 'scope'].includes(key));
  if (extra.length > 0) {
    return { invalid: `invalid args "args.${extra[0]}": an unknown field` };
  }
  if (typeof f.target !== 'string' || f.target.length === 0) {
    return { invalid: 'invalid args "args.target": a named target is required' };
  }
  if (typeof f.registration !== 'string' || f.registration.length === 0) {
    return {
      invalid: 'invalid args "args.registration": the selected registration is required',
    };
  }
  if (typeof f.scope !== 'object' || f.scope === null) {
    return {
      invalid: 'invalid args "args.scope": the every-vs-one choice is required',
    };
  }
  const s = f.scope as Record<string, unknown>;
  const scopeExtra = (keep: string[]): string[] =>
    Object.keys(s).filter((key) => !keep.includes(key));
  if (s.scope === 'every') {
    const extraKeys = scopeExtra(['scope']);
    if (extraKeys.length > 0) {
      return { invalid: `invalid args "args.scope.${extraKeys[0]}": an unknown field` };
    }
    return {
      args: { target: f.target, registration: f.registration, scope: { scope: 'every' } },
    };
  }
  if (s.scope === 'one') {
    if (typeof s.workload !== 'string') {
      return {
        invalid: 'invalid args "args.scope.workload": the workload name is required',
      };
    }
    const extraKeys = scopeExtra(['scope', 'workload']);
    if (extraKeys.length > 0) {
      return { invalid: `invalid args "args.scope.${extraKeys[0]}": an unknown field` };
    }
    return {
      args: {
        target: f.target,
        registration: f.registration,
        scope: { scope: 'one', workload: s.workload },
      },
    };
  }
  return { invalid: 'invalid args "args.scope.scope": "every" or "one" is required' };
};

/**
 * The LOCAL Generate wire (WI-1089), the demo answers: the shared registry's
 * closed choices (every preset's slug and display, in the picker's stable
 * order — the real registry's own wording) and the closed `--needs` set, so
 * the wizard's picker and Rust's gate judge the same sets. The arguments are
 * the validation boundary, as Rust's parser is: a folder, a slug, the name
 * and namespace, the needs kinds and the owner `readId` are all required —
 * a shape without any of them is refused as its arguments, before anything
 * is detected or held.
 */
const SCAFFOLD_RUNTIMES: ReadonlyArray<{ runtime: string; display: string }> = [
  { runtime: 'bun', display: 'Bun' },
  { runtime: 'node-pnpm', display: 'Node.js (pnpm)' },
  { runtime: 'node-yarn', display: 'Node.js (yarn)' },
  { runtime: 'node-npm', display: 'Node.js (npm)' },
  { runtime: 'python-poetry', display: 'Python (poetry)' },
  { runtime: 'python-uv', display: 'Python (uv)' },
  { runtime: 'python-pipenv', display: 'Python (pipenv)' },
  { runtime: 'python-pip', display: 'Python (pip)' },
  { runtime: 'rust', display: 'Rust' },
  { runtime: 'go', display: 'Go' },
  { runtime: 'docker', display: 'Docker' },
  { runtime: 'blank', display: 'blank' },
];

/** The closed launch `--needs` set, in the CLI's own order. */
const SCAFFOLD_NEEDS: ReadonlyArray<string> = ['pg', 'redis', 'disk'];

const scaffoldReadIdOf = (readId: unknown): number | null =>
  typeof readId === 'number' && Number.isSafeInteger(readId) && readId >= 0 ? readId : null;

const scaffoldSuggestArgsOf = (
  args: unknown,
): { folder: string; readId: number } | { invalid: string } => {
  const a = (args ?? {}) as { folder?: unknown; readId?: unknown };
  if (typeof a.folder !== 'string' || a.folder.length === 0) {
    return { invalid: 'invalid args "folder": a chosen folder is required' };
  }
  const readId = scaffoldReadIdOf(a.readId);
  if (readId === null) {
    return { invalid: 'invalid args "readId": a JS-safe non-negative integer is required' };
  }
  return { folder: a.folder, readId };
};

const scaffoldPrepareArgsOf = (
  args: unknown,
): { form: LocalScaffoldArgs; readId: number } | { invalid: string } => {
  const a = (args ?? {}) as { args?: unknown; readId?: unknown };
  if (typeof a.args !== 'object' || a.args === null) {
    return { invalid: 'invalid args "args": the wizard choices are required' };
  }
  const f = a.args as Record<string, unknown>;
  if (typeof f.folder !== 'string' || f.folder.length === 0) {
    return { invalid: 'invalid args "args.folder": a chosen folder is required' };
  }
  if (typeof f.runtimeSlug !== 'string' || f.runtimeSlug.length === 0) {
    return { invalid: 'invalid args "args.runtimeSlug": a runtime slug is required' };
  }
  for (const name of ['name', 'namespace'] as const) {
    if (typeof f[name] !== 'string') {
      return { invalid: `invalid args "args.${name}": a DNS-1123 label is required` };
    }
  }
  if (!Array.isArray(f.needs) || f.needs.some((need) => typeof need !== 'string')) {
    return { invalid: 'invalid args "args.needs": the closed needs kinds are required' };
  }
  const readId = scaffoldReadIdOf(a.readId);
  if (readId === null) {
    return { invalid: 'invalid args "readId": a JS-safe non-negative integer is required' };
  }
  return {
    form: {
      folder: f.folder,
      runtimeSlug: f.runtimeSlug,
      name: f.name as string,
      namespace: f.namespace as string,
      needs: f.needs as string[],
    },
    readId,
  };
};

/**
 * The demo checkout's detection (WI-1089): the bun lockfile, high confidence,
 * the marker named — as the real shared detection answers a bun checkout. A
 * `…/no-lock` folder honestly detects nothing: the blank fallback, the only
 * candidate an empty folder has.
 */
const scaffoldDetectionOf = (folder: string): LocalScaffoldSuggestions['detected'] =>
  folder.endsWith('/no-lock')
    ? [{ runtime: 'blank', confidence: 'fallback', marker: null }]
    : [{ runtime: 'bun', confidence: 'high', marker: 'bun.lock' }];

/**
 * The LOCAL prepare's held answer (WI-1089), as Rust's adapter holds it: the
 * demo folder gets a REAL single-use plan in this same engine — the page
 * confirms it ONCE by `op_execute`, and a discard, a cancel, a lock or a
 * second dispatch makes it `plan_not_found`, exactly the native lifecycle —
 * whose run answers the typed generate outcome and writes NO file anywhere.
 * The review carries the exact demo bytes and the reviewed `.gitignore`
 * effect, so the wizard can render every effect story: `…/-gitignore`
 * reviews (and reports) the append; the default reviews `absent` (none is
 * created); `…/-unverified`'s held run ends the truthful partial
 * `written_but_unverified` (the gitignore not attempted); `…/exists` refuses
 * typed `manifest_exists`, nothing held; an unknown slug refuses typed
 * `unknown_runtime` naming the supported slugs.
 */
const scaffoldPrepareAnswer = (
  form: LocalScaffoldArgs,
  engine: MockOps,
):
  | { scaffold: 'ready'; plan: { view: PlanView; review: unknown } }
  | { scaffold: 'refused'; why: JsonValue } => {
  const preset = SCAFFOLD_RUNTIMES.find((runtime) => runtime.runtime === form.runtimeSlug);
  if (preset === undefined) {
    return {
      scaffold: 'refused',
      why: {
        why: 'unknown_runtime',
        slug: form.runtimeSlug,
        supported: SCAFFOLD_RUNTIMES.map((runtime) => runtime.runtime),
      },
    };
  }
  if (form.folder.endsWith('/exists')) {
    return {
      scaffold: 'refused',
      why: { why: 'manifest_exists', path: `${form.folder}/apprafter/Application.cue` },
    };
  }
  const destination = `${form.folder}/apprafter/Application.cue`;
  const port =
    form.runtimeSlug.startsWith('node') || form.runtimeSlug.startsWith('bun') ? 3000 : 8080;
  const gitignoreAppends = form.folder.endsWith('-gitignore');
  const review = {
    project: form.folder,
    apprafterDir: `${form.folder}/apprafter`,
    destination,
    content: `package apprafter\n\nname: "${form.name}"\nnamespace: "${form.namespace}"\nport: ${port}\n`,
    runtimeSlug: form.runtimeSlug,
    runtimeDisplay: preset.display,
    port,
    name: form.name,
    namespace: form.namespace,
    needs: [...new Set(form.needs)],
    gitignore: gitignoreAppends ? { gitignore: 'append' } : { gitignore: 'absent' },
  };
  const unverified = form.folder.endsWith('-unverified');
  const plan = engine.registerPlan(
    {
      class: 'bounded',
      title: `Generate the local manifest of ${form.name}`,
      target: null,
      changes: [
        {
          kind: 'LocalManifest',
          object: destination,
          action: 'create',
          detail: `${preset.display} · port ${port} · app ${form.name} · namespace ${form.namespace}`,
        },
        {
          kind: 'Gitignore',
          object: `${form.folder}/.gitignore`,
          action: gitignoreAppends ? 'update' : 'keep',
          detail: gitignoreAppends
            ? 'append the one apprafter local line'
            : 'no .gitignore; none is created',
        },
      ],
    },
    unverified
      ? {
          end: () => ({
            result: {
              generate: 'written_but_unverified',
              path: destination,
              detail: 'the written file could not be reread: the demo cannot verify it',
              gitignore: {
                gitignore: 'failed',
                detail: 'not attempted — the manifest could not be verified',
              },
            } as unknown as JsonValue,
          }),
        }
      : {
          end: () => ({
            result: {
              generate: 'done',
              outcome: {
                manifestPath: destination,
                manifestContent: review.content,
                gitignore: gitignoreAppends ? { gitignore: 'appended' } : { gitignore: 'absent' },
              } as unknown as JsonValue,
            },
          }),
        },
  );
  return { scaffold: 'ready', plan: { view: plan, review } };
};

const standalonePrepareArgsOf = (
  args: unknown,
): { form: StandaloneScaffoldArgs; readId: number } | { invalid: string } => {
  const a = (args ?? {}) as { args?: unknown; readId?: unknown };
  if (typeof a.args !== 'object' || a.args === null) {
    return { invalid: 'invalid args "args": the standalone choices are required' };
  }
  const f = a.args as Record<string, unknown>;
  if (typeof f.folder !== 'string' || f.folder.length === 0) {
    return { invalid: 'invalid args "args.folder": a chosen folder is required' };
  }
  if (f.intent !== 'create' && f.intent !== 'replace') {
    return {
      invalid:
        'invalid args "args.intent": the closed Create/Replace intent ("create" | "replace") is required',
    };
  }
  if (typeof f.runtimeSlug !== 'string' || f.runtimeSlug.length === 0) {
    return { invalid: 'invalid args "args.runtimeSlug": a runtime slug is required' };
  }
  for (const name of ['name', 'namespace'] as const) {
    if (typeof f[name] !== 'string') {
      return { invalid: `invalid args "args.${name}": a DNS-1123 label is required` };
    }
  }
  if (!Array.isArray(f.needs) || f.needs.some((need) => typeof need !== 'string')) {
    return { invalid: 'invalid args "args.needs": the closed needs kinds are required' };
  }
  const readId = scaffoldReadIdOf(a.readId);
  if (readId === null) {
    return { invalid: 'invalid args "readId": a JS-safe non-negative integer is required' };
  }
  return {
    form: {
      folder: f.folder,
      intent: f.intent,
      runtimeSlug: f.runtimeSlug,
      name: f.name as string,
      namespace: f.namespace as string,
      needs: f.needs as string[],
    },
    readId,
  };
};

/**
 * The STANDALONE prepare's held answer (WI-1134), as Rust's adapter holds
 * it: the demo folder gets a REAL single-use plan in this same engine — the
 * page confirms it ONCE by `op_execute`, and a discard, a cancel, a lock or
 * a second dispatch makes it `plan_not_found`, exactly the native lifecycle —
 * whose run answers the typed standalone outcome and writes NO file
 * anywhere. The closed intent decides the story, and neither arm silently
 * becomes the other: `create` on `…/exists` refuses typed `manifest_exists`;
 * `replace` on a folder with nothing standing refuses typed
 * `nothing_to_replace`; an unknown slug refuses typed `unknown_runtime`
 * naming the supported slugs. A ready review carries the exact demo bytes,
 * the reviewed `.gitignore` effect (`…/-gitignore` reviews — and reports —
 * the append; the default reviews `absent`), and for a ready REPLACE the
 * reviewed standing file's path and size; `…/legacy` additionally reviews a
 * vendored module whose receipt the run reports removed. `…/-unverified`'s
 * held run ends the truthful partial `written_but_unverified` (the cleanup
 * and the gitignore not attempted).
 */
const standalonePrepareAnswer = (
  form: StandaloneScaffoldArgs,
  engine: MockOps,
):
  | { standalone: 'ready'; plan: { view: PlanView; review: unknown } }
  | { standalone: 'refused'; why: JsonValue } => {
  const preset = SCAFFOLD_RUNTIMES.find((runtime) => runtime.runtime === form.runtimeSlug);
  if (preset === undefined) {
    return {
      standalone: 'refused',
      why: {
        why: 'unknown_runtime',
        slug: form.runtimeSlug,
        supported: SCAFFOLD_RUNTIMES.map((runtime) => runtime.runtime),
      },
    };
  }
  const destination = `${form.folder}/apprafter/Application.cue`;
  const port =
    form.runtimeSlug.startsWith('node') || form.runtimeSlug.startsWith('bun') ? 3000 : 8080;
  const gitignoreAppends = form.folder.endsWith('-gitignore');
  const standing = form.folder.endsWith('/exists')
    ? { path: destination, sizeBytes: 'old bytes\n'.length }
    : null;
  if (form.intent === 'create' && standing !== null) {
    return { standalone: 'refused', why: { why: 'manifest_exists', path: destination } };
  }
  if (form.intent === 'replace' && standing === null) {
    return { standalone: 'refused', why: { why: 'nothing_to_replace', path: destination } };
  }
  const legacyPaths = form.folder.endsWith('/legacy')
    ? ['apprafter/cue.mod', 'apprafter/cue.mod/pkg.cue']
    : null;
  const review = {
    project: form.folder,
    apprafterDir: `${form.folder}/apprafter`,
    destination,
    content: `package apprafter\n\nname: "${form.name}"\nnamespace: "${form.namespace}"\nport: ${port}\n`,
    ...(standing !== null ? { replaces: standing } : {}),
    runtimeSlug: form.runtimeSlug,
    runtimeDisplay: preset.display,
    port,
    name: form.name,
    namespace: form.namespace,
    needs: [...new Set(form.needs)],
    gitignore: gitignoreAppends ? { gitignore: 'append' } : { gitignore: 'absent' },
    ...(legacyPaths !== null ? { legacyModule: { paths: [...legacyPaths] } } : {}),
  };
  const unverified = form.folder.endsWith('-unverified');
  const plan = engine.registerPlan(
    {
      class: 'bounded',
      title: `Generate the standalone manifest of ${form.name}`,
      target: null,
      changes: [
        {
          kind: 'LocalManifest',
          object: destination,
          action: standing !== null ? ('replace' as const) : ('create' as const),
          detail:
            standing !== null
              ? `${preset.display} · port ${port} · app ${form.name} · namespace ${form.namespace} · replaces a ${standing.sizeBytes}-byte manifest`
              : `${preset.display} · port ${port} · app ${form.name} · namespace ${form.namespace}`,
        },
        ...(legacyPaths !== null
          ? [
              {
                kind: 'LegacyModule',
                object: `${form.folder}/apprafter/cue.mod`,
                action: 'delete' as const,
                detail: `remove the stale vendored module (${legacyPaths.length} reviewed paths)`,
              },
            ]
          : []),
        {
          kind: 'Gitignore',
          object: `${form.folder}/.gitignore`,
          action: gitignoreAppends ? ('update' as const) : ('keep' as const),
          detail: gitignoreAppends
            ? 'append the one apprafter local line'
            : 'no .gitignore; none is created',
        },
      ],
    },
    unverified
      ? {
          end: () => ({
            result: {
              generate: 'written_but_unverified',
              path: destination,
              detail: 'the written file could not be reread: the demo cannot verify it',
              cleanup: {
                cleanup: 'not_attempted',
                detail: 'not attempted — the manifest could not be verified',
              },
              gitignore: {
                gitignore: 'failed',
                detail: 'not attempted — the manifest could not be verified',
              },
            } as unknown as JsonValue,
          }),
        }
      : {
          end: () => ({
            result: {
              generate: 'done',
              outcome: {
                manifest: {
                  manifest: standing !== null ? 'replaced' : 'created',
                  path: destination,
                  content: review.content,
                },
                cleanup:
                  legacyPaths !== null
                    ? {
                        cleanup: 'removed',
                        removed: [...legacyPaths].reverse(),
                      }
                    : { cleanup: 'absent' },
                gitignore: gitignoreAppends ? { gitignore: 'appended' } : { gitignore: 'absent' },
              } as unknown as JsonValue,
            },
          }),
        },
  );
  return { standalone: 'ready', plan: { view: plan, review } };
};

/**
 * The review row's repo display fact (the CLI's `app add` review wording):
 * the scheme, any `.git` suffix, and any embedded login/query/fragment cut —
 * the host and path, never the raw typed text.
 */
const appAddRepoDisplay = (repoUrl: string): string => {
  const body = repoUrl.trim().replace(/^[a-z][a-z0-9+.-]*:\/\//i, '');
  const cut = (body.split(/[?#]/)[0] ?? body).replace(/\.git$/i, '');
  // The scp spelling's login is a display cut, never a wire fact: a colon
  // starting the path after a path-free `user@host` prefix sheds the user.
  const colon = cut.indexOf(':');
  const head = colon === -1 ? cut : cut.slice(0, colon);
  if (colon !== -1 && !head.includes('/') && head.includes('@')) {
    return `${head.slice(head.lastIndexOf('@') + 1)}${cut.slice(colon)}`;
  }
  return cut;
};

/**
 * The demo forward's one honest output line and its typed readiness fact: the
 * registration's own destination namespace, the picked workload's service and
 * workload names, the pinned local port (the caller's override or the CLI
 * default 8080) and the demo container port (the override or 80) — exactly the
 * typed `OpenReady` fields, and never a URL.
 */
const appOpenForward = (
  target: string,
  registration: string,
  picked: string,
  containerPort: number | null,
  localPort: number | null,
): OpEvent[] => {
  const namespace = APP_ROWS[target]?.find(
    (row) => row.name === registration,
  )?.destinationNamespace;
  if (typeof namespace !== 'string') {
    throw new Error(`no demo facts for ${target}/${registration}`);
  }
  return [
    { kind: 'output', stream: 'stdout', text: `[${picked}] forwarding on loopback\n` },
    {
      kind: 'ready',
      forward: {
        localPort: localPort ?? 8080,
        namespace,
        service: picked,
        workload: picked,
        containerPort: containerPort ?? 80,
      },
    },
  ];
};

/**
 * The demo stream's two lines — one per stream — named for the pod, the picked
 * workload, or the registration's first workload, exactly the selection the
 * command ran with, and the typed counts that match those bytes.
 */
const appLogsStream = (registration: string, selected: string) => {
  const stdout = `[${selected}] serving requests\n`;
  const stderr = `[${registration}] one warning line\n`;
  const events: OpEvent[] = [
    { kind: 'output', stream: 'stdout', text: stdout },
    { kind: 'output', stream: 'stderr', text: stderr },
  ];
  const counts = {
    stdoutEvents: 1,
    stderrEvents: 1,
    stdoutBytes: stdout.length,
    stderrBytes: stderr.length,
  };
  return { events, counts };
};

/** The honest zero counts of a `--tail=0` read: nothing streamed, still `ran`. */
const EMPTY_COUNTS = { stdoutEvents: 0, stderrEvents: 0, stdoutBytes: 0, stderrBytes: 0 };

/**
 * The typed `ran`/`exited 0` answer a finite demo read finishes with — a
 * `--tail=0` read included: an empty stream is `ran` with zero counts, never
 * the refusal's shape.
 */
const appLogsRan = (
  target: string,
  registration: string,
  counts: ReturnType<typeof appLogsStream>['counts'],
): { result: JsonValue } => {
  const workloads = REGISTRATIONS[target]?.[registration]?.workloads.map((ref) => ref.name) ?? [];
  const namespace = APP_ROWS[target]?.find(
    (row) => row.name === registration,
  )?.destinationNamespace;
  if (namespace === undefined || namespace === null || workloads.length === 0) {
    throw new Error(`no demo facts for ${target}/${registration}`);
  }
  return {
    result: {
      logs: 'ran',
      namespace,
      workloads,
      end: { end: 'exited', exit: 0, counts },
    } as unknown as JsonValue,
  };
};

/** The mock's D.5 command handlers, over the ops engine and the target store. */
export function d5Handlers(
  engine: MockOps,
  store: MockStore,
  holdReads: readonly (
    | 'status'
    | 'top'
    | 'platform'
    | 'apps'
    | 'app-status'
    | 'approvals'
    | 'plan'
    | 'add-source'
  )[] = [],
): Record<string, Handler> {
  cancelAllReads();
  const d5: MockD5 = {
    pendingReads: new Map(),
    trace: [],
    holdReads: new Set(holdReads),
    cases: new Map(),
    toggles: new Map(),
    inbox: demoInbox(),
    nextInboxId: 3,
    pins: seedPins(),
    planPhases: seedPlanPhases(),
  };
  current = d5;

  const overlays = new Map<string, PlatformMutationOverlay>();

  const targetOf = (args: unknown): string | null => {
    const { target } = (args ?? {}) as { target?: string };
    return target ?? null;
  };

  const handlers: Record<string, Handler> = {
    cluster_status: (args) =>
      liveRead(d5, store, args, (cases) => statusFixture(cases.status), 'status'),
    cluster_top: (args) => liveRead(d5, store, args, (cases) => topFixture(cases.top), 'top'),
    platform_show: (args) =>
      liveRead(
        d5,
        store,
        args,
        (cases, target) => applyPlatformOverlay(platformFixture(cases.platform), overlays, target),
        'platform',
      ),
    // The D.6 app list (WI-1053) rides the same shared machinery: the page's
    // read id, the duplicate refusal, `read_cancel`, and the lock/quit
    // cancellation are all the liveRead discipline the other three reads use.
    // Its rows do not come from the generated per-kind fixture ids; the demo
    // The D.6 app list (WI-1053; WI-1158) rides the same shared machinery: the page's
    // read id, the duplicate refusal, `read_cancel`, and the lock/quit cancellation
    // are all the liveRead discipline the other three reads use. The READ scope — the
    // optional project/allProjects/allManaged selectors, defaulted like Rust's — is
    // the read's identity: the rows it answers are the scope's own, and a mistyped
    // selector refuses as its arguments (no trace, no pending id, nothing reserved).
    app_list: (args) => {
      const scope = appListScopeOf(args);
      if ('invalid' in scope) return Promise.reject(scope.invalid);
      return liveRead(
        d5,
        store,
        args,
        (_cases, target) => ({
          reach: { status: 'reached' },
          report: appRowsFor(target, scope),
          at: D5_FIXTURES.at,
        }),
        'apps',
      );
    },
    // The D.6 app status (WI-1057; WI-1158) rides the same held live-read machinery —
    // the page's read id, the duplicate refusal, `read_cancel`, and the lock/quit
    // cancellation — with the selectors the command runs by: a shape without the
    // registration, or with a mistyped pick or scope selector, refuses as its
    // arguments (no trace, no pending id), and the answer is the registration's whole
    // typed facts under the SAME visibility the row's list was read under.
    app_status: (args) => {
      const selectors = appStatusSelectors(args);
      if ('invalid' in selectors) return Promise.reject(selectors.invalid);
      const scope = appListScopeOf(args);
      if ('invalid' in scope) return Promise.reject(scope.invalid);
      return liveRead(
        d5,
        store,
        args,
        (_cases, target) => ({
          reach: { status: 'reached' },
          report: registrationAnswer(
            target,
            selectors.registration,
            selectors.workload,
            scope,
            d5.pins,
          ),
          at: D5_FIXTURES.at,
        }),
        'app-status',
      );
    },
    // The D.7 Approvals list (WI-1180) rides the same shared machinery: the page's
    // read id, the duplicate refusal, `read_cancel`, and the lock/quit cancellation
    // are all the liveRead discipline the other reads use. Its rows are the demo's
    // whole MigrationPlans list — every phase, every namespace.
    migration_plans: (args) =>
      liveRead(
        d5,
        store,
        args,
        (_cases, target) => ({
          reach: { status: 'reached' },
          report: planRowsFor(target, d5.planPhases),
          at: D5_FIXTURES.at,
        }),
        'approvals',
      ),
    // One exact plan's read (WI-1180): the exact namespace+name ARE the identity —
    // the answer is THAT address's detail, `missing` for any address the demo does
    // not hold (a reached report, never an error). A shape without the namespace
    // or the name refuses as its arguments (no trace, no pending id, nothing
    // reserved).
    migration_plan: (args) => {
      const parsed = planArgsOf(args);
      if ('invalid' in parsed) return Promise.reject(parsed.invalid);
      return liveRead(
        d5,
        store,
        args,
        (_cases, target) => ({
          reach: { status: 'reached' },
          report: planAnswerFor(target, parsed.namespace, parsed.name, d5.planPhases),
          at: D5_FIXTURES.at,
        }),
        'plan',
      );
    },
    // The D.6 Add-source inspection (WI-1081) rides the same held live-read
    // machinery — the page's read id, the duplicate refusal, `read_cancel`, and
    // the lock/quit cancellation — with the chosen folder and its optional
    // remote as the identity. A shape without the folder, or with a mistyped
    // remote or id, refuses as its arguments (no trace, no pending id), and the
    // answer is the whole typed report: Git beside manifest, the partial shapes
    // among them (no cue tool beside Git facts, no git beside the manifest's
    // own `missing`). It answers about a folder, never a cluster: no reach, no
    // receipt on the wire.
    add_source_inspect: (args) => {
      const parsed = addSourceArgsOf(args);
      if ('invalid' in parsed) return Promise.reject(parsed.invalid);
      const { path, readId } = parsed;
      d5.trace.push({ kind: 'add-source', id: String(readId) });
      return new Promise((resolve, reject) => {
        if (d5.pendingReads.has(readId)) {
          // A duplicate active id: refused without replacing the original (B20).
          reject({
            code: DESKTOP_ERROR_CODES.INTERNAL,
            message: `read ${readId} is already running: cancel it first, or pick another id`,
            help: null,
            causes: [],
            fields: {},
          });
          return;
        }
        const trip = () => {
          if (d5.pendingReads.get(readId)?.trip === trip) d5.pendingReads.delete(readId);
          reject(cancelled());
        };
        const pending: PendingRead = {
          trip,
          settle: (outcome) => {
            if (d5.pendingReads.get(readId)?.trip !== trip) return;
            d5.pendingReads.delete(readId);
            if (outcome.kind === 'cancel') {
              reject(cancelled());
            } else if (outcome.kind === 'refusal') {
              // A refused inspection is the command's refusal, not half an
              // answer: the codeless safe sentence, as Rust's wrapper gives.
              reject({ code: null, message: outcome.reason, help: null, causes: [], fields: {} });
            } else {
              resolve(addSourceAnswer(path));
            }
          },
        };
        d5.pendingReads.set(readId, pending);
        if (!d5.holdReads.has('add-source')) {
          // A macrotask, so a `read_cancel` that arrives first genuinely trips
          // the read.
          setTimeout(() => pending.settle({ kind: 'value' }), 0);
        }
      });
    },
    // The D.6 Validate read (WI-1131) rides the same held live-read machinery
    // — the page's read id, the duplicate refusal, `read_cancel`, and the
    // lock/quit cancellation — with the explicitly selected source as the
    // whole identity. A shape without the selection, or with a mistyped id,
    // refuses as its arguments (no trace, no pending id), and the answer is
    // the whole typed verdict: scope and roster beside the exact findings.
    // It answers about a folder, never a cluster: no reach, no receipt on
    // the wire.
    // The D.6 Add-form hints read (WI-1163) rides the same held live-read
    // machinery — the page's read id, the duplicate refusal, `read_cancel`,
    // and the lock/quit cancellation — with the NAMED TARGET as the whole
    // identity. A shape without the target, or with a mistyped id, refuses as
    // its arguments (no trace, no pending id). The answer is the demo
    // cluster's own typed hints: the namespace names it lists beside the
    // PlatformStack's honest unset default — best-effort facts, never a
    // prepare prerequisite and never a claim about an unobserved default.
    app_add_hints: (args) => {
      const parsed = hintsArgsOf(args);
      if ('invalid' in parsed) return Promise.reject(parsed.invalid);
      const { target, readId } = parsed;
      d5.trace.push({ kind: 'add-hints', id: String(readId) });
      return new Promise((resolve, reject) => {
        if (d5.pendingReads.has(readId)) {
          // A duplicate active id: refused without replacing the original (B20).
          reject({
            code: DESKTOP_ERROR_CODES.INTERNAL,
            message: `read ${readId} is already running: cancel it first, or pick another id`,
            help: null,
            causes: [],
            fields: {},
          });
          return;
        }
        const trip = () => {
          if (d5.pendingReads.get(readId)?.trip === trip) d5.pendingReads.delete(readId);
          reject(cancelled());
        };
        const pending: PendingRead = {
          trip,
          settle: (outcome) => {
            if (d5.pendingReads.get(readId)?.trip !== trip) return;
            d5.pendingReads.delete(readId);
            if (outcome.kind === 'cancel') {
              reject(cancelled());
            } else if (outcome.kind === 'refusal') {
              reject({ code: null, message: outcome.reason, help: null, causes: [], fields: {} });
            } else {
              resolve(hintsAnswer(target));
            }
          },
        };
        d5.pendingReads.set(readId, pending);
        if (!d5.holdReads.has('add-hints')) {
          // A macrotask, so a `read_cancel` that arrives first genuinely trips
          // the read.
          setTimeout(() => pending.settle({ kind: 'value' }), 0);
        }
      });
    },
    app_validate: (args) => {
      const parsed = validateArgsOf(args);
      if ('invalid' in parsed) return Promise.reject(parsed.invalid);
      const { path, readId } = parsed;
      d5.trace.push({ kind: 'validate', id: String(readId) });
      return new Promise((resolve, reject) => {
        if (d5.pendingReads.has(readId)) {
          // A duplicate active id: refused without replacing the original (B20).
          reject({
            code: DESKTOP_ERROR_CODES.INTERNAL,
            message: `read ${readId} is already running: cancel it first, or pick another id`,
            help: null,
            causes: [],
            fields: {},
          });
          return;
        }
        const trip = () => {
          if (d5.pendingReads.get(readId)?.trip === trip) d5.pendingReads.delete(readId);
          reject(cancelled());
        };
        const pending: PendingRead = {
          trip,
          settle: (outcome) => {
            if (d5.pendingReads.get(readId)?.trip !== trip) return;
            d5.pendingReads.delete(readId);
            if (outcome.kind === 'cancel') {
              reject(cancelled());
            } else if (outcome.kind === 'refusal') {
              // A refused read is the command's refusal, not half a verdict:
              // the codeless safe sentence, as Rust's wrapper gives.
              reject({ code: null, message: outcome.reason, help: null, causes: [], fields: {} });
            } else {
              resolve(validateAnswer(path));
            }
          },
        };
        d5.pendingReads.set(readId, pending);
        if (!d5.holdReads.has('validate')) {
          // A macrotask, so a `read_cancel` that arrives first genuinely trips
          // the read.
          setTimeout(() => pending.settle({ kind: 'value' }), 0);
        }
      });
    },
    read_cancel: (args) => {
      const { readId } = (args ?? {}) as { readId?: number };
      // An ended or unknown id is a no-op, as Rust's is; a malformed id owns
      // nothing, so there is nothing to trip.
      if (typeof readId === 'number' && Number.isSafeInteger(readId) && readId >= 0) {
        d5.trace.push({ kind: 'read-cancel', id: String(readId) });
        d5.pendingReads.get(readId)?.trip();
      }
      return null;
    },
    op_start_node_status: (args) => {
      const target = targetOf(args);
      if (target === null || target.length === 0) {
        return Promise.reject('invalid args "target": a named target is required');
      }
      // The unknown target ANSWERS an OpId: the operation registers, then fails
      // with the store's own refusal on its lifecycle — never a handler rejection
      // and never a fabricated node answer (WI-813 correction pass). Overrides
      // route genuine answers for EXISTING targets only, exactly as the reads do.
      const cases = routedCasesOf(d5, store, target);
      // The existing operation lifecycle: the page follows the OpId it answers
      // with `opSubscribe` and a `Channel<OpEvent>`; the finished Outcome is the
      // generated node answer — the engine wraps its run result in the completed
      // Outcome, so the run hands it the NodeStatus that Outcome carries, exactly
      // as Rust's `json_outcome` does.
      const opId = engine.startRead(`Node status · ${target}`, target, {
        end: () => {
          if (cases === null) return { error: storeRefused(store, target) };
          const outcome = nodeOutcome(cases.node);
          if (outcome.status !== 'completed') throw new Error('a cancelled node fixture');
          return { result: outcome.result as unknown as JsonValue };
        },
      });
      d5.trace.push({ kind: 'node-start', id: String(opId) });
      return Promise.resolve(opId);
    },
    // The D.6 app-logs operation (WI-1065), over the EXISTING operation engine —
    // the page follows the OpId (`opSubscribe`) and stops it (`opCancel`), a lock
    // cancels it, and a held follow leaves no timer behind: the run streams its
    // events on the launch tick and then simply stays running. The demo answers:
    // a target the store does not hold ANSWERS an OpId and fails with the store's
    // own refusal; a registration the demo table does not hold is the completed
    // typed `refused`/`missing` answer, no events, no invented child; a finite
    // read (the default `tail: -1`, like the CLI's own omitted flag) streams one
    // line per stream and ends completed `ran`/`exited 0` with the counts;
    // `--tail=0` honestly streams nothing and is still `ran` with zero counts —
    // never the refusal's shape; a follow streams and STAYS RUNNING until the
    // page's stop or a lock ends it cancelled, exactly the terminal Rust reaches.
    op_start_app_logs: (args) => {
      const parsed = appLogsArgsOf(args);
      if ('invalid' in parsed) return Promise.reject(parsed.invalid);
      const { target, registration, workload, pod, follow, tail } = parsed;
      const traced = (opId: number) => {
        d5.trace.push({ kind: 'app-logs-start', id: String(opId) });
        return Promise.resolve(opId);
      };
      if (routedCasesOf(d5, store, target) === null) {
        const opId = engine.startRead(`App logs · ${registration}`, target, {
          end: () => ({ error: storeRefused(store, target) }),
        });
        return traced(opId);
      }
      const demo = REGISTRATIONS[target]?.[registration];
      if (demo === undefined) {
        const opId = engine.startRead(`App logs · ${registration}`, target, {
          end: () => ({
            result: { logs: 'refused', why: { why: 'missing' } } as unknown as JsonValue,
          }),
        });
        return traced(opId);
      }
      const selected = pod ?? workload ?? demo.workloads[0]?.name ?? registration;
      const stream = appLogsStream(registration, selected);
      const run: MockRun = follow
        ? {
            events: stream.events,
            end: () => appLogsRan(target, registration, stream.counts),
            hold: true,
          }
        : tail === 0
          ? { end: () => appLogsRan(target, registration, EMPTY_COUNTS) }
          : { events: stream.events, end: () => appLogsRan(target, registration, stream.counts) };
      const opId = engine.startRead(`App logs · ${registration}`, target, run);
      return traced(opId);
    },
    // The D.6 app-open operation (WI-1070), over the EXISTING operation
    // engine — the page follows the OpId (`opSubscribe`) and stops it
    // (`opCancel`), a lock cancels it, and the held forward leaves no timer
    // behind: its events land on the launch tick and it stays running, as
    // Rust's forward does until a stop. The demo answers, never with noise
    // and never with a browser or network: a target the store does not hold
    // ANSWERS an OpId and fails with the store's own refusal; a registration
    // the demo table does not hold is the completed typed `refused`/`missing`
    // answer; the legacy unlabelled registration is the typed
    // `refused`/`no_workloads`; a mistyped workload pick is the typed
    // `refused`/`unknown_workload` with the available names, and a bundle
    // with no pick is the typed `refused`/`choose_workload` — no
    // first-workload guess; `localPort: 0`
    // is the typed `refused`/`local_port_zero` (there is no honest
    // localhost:0); the api registration (a crash-looping pod) is the typed
    // `refused`/`unhealthy` with the FRESH sync/health facts — honoured into
    // the real forward only when the caller sends that exact pair back as the
    // ack, as Rust re-checks; and the healthy forward streams one line, the
    // typed `ready` fact (the picked workload's own fields, the override-or-
    // default ports) and STAYS RUNNING until the stop or a lock.
    // `openBrowser` is recorded on the trace and opens nothing.
    op_start_app_open: (args) => {
      const parsed = appOpenArgsOf(args);
      if ('invalid' in parsed) return Promise.reject(parsed.invalid);
      const { target, registration, workload, containerPort, localPort, ack, openBrowser } = parsed;
      const traced = (opId: number) => {
        d5.trace.push({ kind: 'app-open-start', id: String(opId) });
        if (openBrowser) d5.trace.push({ kind: 'app-open-browser', id: String(opId) });
        return Promise.resolve(opId);
      };
      if (routedCasesOf(d5, store, target) === null) {
        const opId = engine.startRead(`App open · ${registration}`, target, {
          end: () => ({ error: storeRefused(store, target) }),
        });
        return traced(opId);
      }
      const demo = REGISTRATIONS[target]?.[registration];
      const refused = (why: JsonValue) => {
        const opId = engine.startRead(`App open · ${registration}`, target, {
          end: () => ({ result: { open: 'refused', why } as unknown as JsonValue }),
        });
        return traced(opId);
      };
      if (demo === undefined) return refused({ why: 'missing' });
      // The health gate comes BEFORE the workload decision (Core's refusal
      // order): the api registration's pods crash-loop, so the fresh read is
      // not Healthy and only the ack carrying exactly the shown pair
      // proceeds — whatever the workload pick said.
      if (registration === 'api-prod') {
        const fresh = { sync: 'Synced', health: 'Degraded' };
        if (ack?.sync !== fresh.sync || ack?.health !== fresh.health) {
          return refused({ why: 'unhealthy', ...fresh });
        }
      }
      if (demo.application === null || demo.workloads.length === 0) {
        return refused({ why: 'no_workloads' });
      }
      const picked =
        demo.workloads.find((ref) => ref.name === workload) ?? demo.workloads[0] ?? null;
      if (workload !== null && (picked === null || picked.name !== workload)) {
        return refused({
          why: 'unknown_workload',
          asked: workload,
          available: demo.workloads.map((ref) => ref.name),
        });
      }
      if (workload === null && demo.workloads.length > 1) {
        return refused({
          why: 'choose_workload',
          available: demo.workloads.map((ref) => ref.name),
        });
      }
      if (picked === null) return refused({ why: 'no_workloads' });
      if (localPort === 0) return refused({ why: 'local_port_zero' });
      const opId = engine.startRead(`App open · ${registration}`, target, {
        events: appOpenForward(target, registration, picked.name, containerPort, localPort),
        hold: true,
        end: () => ({ result: { open: 'forwarded' } as unknown as JsonValue }),
      });
      return traced(opId);
    },
    // The D.6 app-add prepare (WI-1085), over the EXISTING operation engine —
    // the page follows the OpId (`opSubscribe`) and stops it (`opCancel`), a
    // lock cancels it, exactly like the operations beside it. The demo answers,
    // never with a network: a target the store does not hold ANSWERS an OpId
    // and fails with the store's own refusal; a well-formed form over a real
    // target ends completed with the typed `ready` answer, HOLDING the bounded
    // review as a real plan in this same engine — the derived Argo name
    // (`<logicalName>-<env>`, never a page-supplied one), the review rows, the
    // 10-minute expiry — which the page's `op_execute` runs ONCE (the run
    // answers the typed `created` with that derived name; a second dispatch,
    // a discard, a cancel, a lock or a quit makes it `plan_not_found`, exactly
    // as Rust's operation manager does). Nothing here registers, probes or
    // writes: the demo cluster's one create is the run's own answer.
    op_start_app_add_prepare: (args) => {
      const parsed = appAddArgsOf(args);
      if ('invalid' in parsed) return Promise.reject(parsed.invalid);
      const form = parsed.args;
      const traced = (opId: number) => {
        d5.trace.push({ kind: 'app-add-start', id: String(opId) });
        return Promise.resolve(opId);
      };
      if (routedCasesOf(d5, store, form.target) === null) {
        const opId = engine.startRead(`Add application · ${form.logicalName}`, form.target, {
          end: () => ({ error: storeRefused(store, form.target) }),
        });
        return traced(opId);
      }
      const derived = form.env === null ? form.logicalName : `${form.logicalName}-${form.env}`;
      // The reachability choice mirrors Rust's gate: a REQUESTED check is
      // never silently skipped for a remote the probe cannot safely take.
      // The demo never canonicalises the page's words and never runs a
      // child, so any non-HTTPS remote with the check asked for answers the
      // typed `probe_unavailable`/`unsafe_form` — nothing held, nothing
      // read; only `skipGitCheck` proceeds, exactly as Rust's explicit opt-
      // out does. (An `https://` remote is the probeable shape, and the
      // canonicalising aliases are Rust's own answers, never the mock's.)
      if (!form.skipGitCheck && !form.repoUrl.startsWith('https://')) {
        const opId = engine.startRead(`Add application · ${form.logicalName}`, form.target, {
          end: () => ({
            result: {
              prepare: 'probe_unavailable',
              why: 'unsafe_form',
              repo: appAddRepoDisplay(form.repoUrl),
            } as unknown as JsonValue,
          }),
        });
        return traced(opId);
      }
      const repo = appAddRepoDisplay(form.repoUrl);
      const review: Parameters<MockOps['registerPlan']>[0] = {
        class: 'bounded',
        title: `Register Argo CD Application '${derived}'`,
        target: form.target,
        changes: [
          { kind: 'Application', object: derived, action: 'create', detail: `repository: ${repo}` },
          {
            kind: 'Application',
            object: derived,
            action: 'create',
            detail: `path: ${form.directory}`,
          },
          ...(form.env === null
            ? []
            : [
                {
                  kind: 'Application',
                  object: derived,
                  action: 'create' as const,
                  detail: `environment: ${form.env}`,
                },
              ]),
        ],
      };
      const opId = engine.startRead(`Add application · ${form.logicalName}`, form.target, {
        end: () => {
          const plan = engine.registerPlan(review, {
            end: () => ({ result: { applied: 'created', name: derived } as unknown as JsonValue }),
          });
          return { result: { prepare: 'ready', plan } as unknown as JsonValue };
        },
      });
      return traced(opId);
    },
    // The D.6 Remove prepare (WI-1099), over the EXISTING operation engine —
    // the page follows the OpId (`opSubscribe`) and stops it (`opCancel`), a
    // lock cancels it. The demo answers, never with a network: a target the
    // store does not hold ANSWERS an OpId and fails with the store's own
    // refusal; a registration the demo table does not hold is the completed
    // typed `refused`/`missing` answer; a group asked of an UNLABELLED
    // registration is the typed `refused`/`unaddressable_group` — the group
    // is derived from the ROW's actual label, never the page's words. A
    // well-formed form over a real registration ends completed with the
    // typed `ready` answer, HOLDING a REAL DESTRUCTIVE review as a plan in
    // this same engine — class `destructive`, so `op_execute` asks the
    // standard gesture first and runs it ONCE. The run answers the typed
    // applied receipts, each delete an ACCEPTED REQUEST (never a claimed
    // disappearance — the demo names no cluster fact it does not have); a
    // second dispatch, a discard, a cancel or a lock makes it
    // `plan_not_found`/cancelled, exactly as the engine does, and a declined
    // gesture mutates nothing.
    op_start_app_remove_prepare: (args) => {
      const parsed = appRemoveArgsOf(args);
      if ('invalid' in parsed) return Promise.reject(parsed.invalid);
      const form = parsed.args;
      const traced = (opId: number) => {
        d5.trace.push({ kind: 'app-remove-start', id: String(opId) });
        return Promise.resolve(opId);
      };
      if (routedCasesOf(d5, store, form.target) === null) {
        const opId = engine.startRead(`Remove application · ${form.registration}`, form.target, {
          end: () => ({ error: storeRefused(store, form.target) }),
        });
        return traced(opId);
      }
      const demo = REGISTRATIONS[form.target]?.[form.registration];
      const refused = (why: JsonValue) => {
        const opId = engine.startRead(`Remove application · ${form.registration}`, form.target, {
          end: () => ({ result: { prepare: 'refused', why } as unknown as JsonValue }),
        });
        return traced(opId);
      };
      if (demo === undefined) {
        return refused({ why: 'missing', selected: form.registration });
      }
      // The scope, resolved against the demo's OWN rows: the group exists
      // only where the row's actual label says so, and its members are the
      // rows that carry it — the `web` group of this demo is the selected
      // row alone.
      const members: string[] =
        form.scope === 'this_registration'
          ? [form.registration]
          : demo.application === null
            ? []
            : Object.entries(REGISTRATIONS[form.target] ?? {})
                .filter(([, row]) => row.application === demo.application)
                .map(([name]) => name);
      if (form.scope === 'logical_group' && members.length === 0) {
        return refused({ why: 'unaddressable_group', selected: form.registration });
      }
      const title =
        form.scope === 'this_registration'
          ? `Remove Argo CD Application '${form.registration}'`
          : `Remove application '${demo.application}' (${members.length} registration${members.length === 1 ? '' : 's'})`;
      const review: Parameters<MockOps['registerPlan']>[0] = {
        class: 'destructive',
        title,
        target: form.target,
        changes: [
          ...members.map((name) => ({
            kind: 'ArgoApplication',
            object: name,
            action: 'delete' as const,
            detail: `workloads: ${
              REGISTRATIONS[form.target]?.[name]?.workloads.map((ref) => ref.name).join(', ') ||
              'none'
            }`,
          })),
          // A cascade review names the data consequence after each member —
          // honestly "not enumerated" (the demo reads no cluster); keep-data
          // starts no data row at all.
          ...(form.keepData
            ? []
            : members.map((name) => ({
                kind: 'DataAtRisk',
                object: name,
                action: 'delete' as const,
                detail:
                  'no manifest-declared data kinds — the operator-owned claims were not enumerated',
              }))),
          {
            kind: 'SyncedResources',
            object: form.registration,
            action: form.keepData ? ('keep' as const) : ('delete' as const),
            detail: form.keepData
              ? 'keep-data — the synced resources are retained'
              : "a plain remove requests Argo CD's ordinary cascading cleanup of the synced resources",
          },
        ],
      };
      const opId = engine.startRead(`Remove application · ${form.registration}`, form.target, {
        end: () => {
          const plan = engine.registerPlan(review, {
            end: () => ({
              result: {
                removed: 'applied',
                receipts: members.map((name) => ({
                  registration: name,
                  finalizers: null,
                  delete: { outcome: 'requested' },
                })),
              } as unknown as JsonValue,
            }),
          });
          return { result: { prepare: 'ready', plan } as unknown as JsonValue };
        },
      });
      return traced(opId);
    },
    // The D.6 Restart prepare (WI-1110), over the EXISTING operation engine —
    // the page follows the OpId (`opSubscribe`) and stops it (`opCancel`), a
    // lock cancels it. The demo answers, never with a network: a target the
    // store does not hold ANSWERS an OpId and fails with the store's own
    // refusal; a registration the demo table does not hold is the completed
    // typed `refused`/`missing` answer; nothing synced (docs-prod) is the
    // typed `refused`/`no_observed_inventory`; an explicit workload the row
    // does not track is the typed `refused`/`unknown_workload` naming the
    // row's actual workloads. A well-formed form over a real registration
    // ends completed with the typed `ready` answer, HOLDING a REAL BOUNDED
    // review as a plan in this same engine — class `bounded`, so
    // `op_execute` asks NO destructive gesture and runs it ONCE. The run
    // answers the typed applied facts, each roll an ACCEPTED REQUEST and
    // each record RECORDED on the CR the demo's own status read finds —
    // never a claim that the pods were replaced or the rollout completed
    // (the demo names no cluster fact it does not have, and neither the
    // review nor any receipt carries a completion state). A second dispatch,
    // a discard, a cancel or a lock makes it `plan_not_found`/cancelled,
    // exactly as the engine does.
    op_start_app_restart_prepare: (args) => {
      const parsed = appRestartArgsOf(args);
      if ('invalid' in parsed) return Promise.reject(parsed.invalid);
      const form = parsed.args;
      const traced = (opId: number) => {
        d5.trace.push({ kind: 'app-restart-start', id: String(opId) });
        return Promise.resolve(opId);
      };
      if (routedCasesOf(d5, store, form.target) === null) {
        const opId = engine.startRead(`Restart application · ${form.registration}`, form.target, {
          end: () => ({ error: storeRefused(store, form.target) }),
        });
        return traced(opId);
      }
      const demo = REGISTRATIONS[form.target]?.[form.registration];
      const refused = (why: JsonValue) => {
        const opId = engine.startRead(`Restart application · ${form.registration}`, form.target, {
          end: () => ({ result: { prepare: 'refused', why } as unknown as JsonValue }),
        });
        return traced(opId);
      };
      if (demo === undefined) {
        return refused({ why: 'missing', selected: form.registration });
      }
      // The selected set, resolved against the demo's OWN rows: `every` is
      // every workload the registration tracks, in list order; `one` is the
      // explicitly picked workload — never a guess past it.
      const tracked = demo.workloads.map((ref) => ({ name: ref.name, namespace: ref.namespace }));
      if (tracked.length === 0) {
        return refused({ why: 'no_observed_inventory', selected: form.registration });
      }
      const picked = form.scope.scope === 'one' ? form.scope.workload : null;
      if (picked !== null && !tracked.some((row) => row.name === picked)) {
        return refused({
          why: 'unknown_workload',
          asked: picked,
          available: tracked.map((row) => row.name),
        });
      }
      const selected = picked !== null ? tracked.filter((row) => row.name === picked) : tracked;
      const title =
        selected.length === 1
          ? `Restart application '${form.registration}'`
          : `Restart application '${form.registration}' (${selected.length} workloads)`;
      const review: Parameters<MockOps['registerPlan']>[0] = {
        class: 'bounded',
        title,
        target: form.target,
        changes: selected.flatMap((row) => [
          {
            kind: 'Deployment',
            object: row.name,
            action: 'update' as const,
            detail: `namespace ${row.namespace} — request a Deployment restart (the demo does not read the replica count)`,
          },
          {
            kind: 'Application',
            object: row.name,
            action: 'update' as const,
            detail: `namespace ${row.namespace} — the record under apprafter.io/restarted-at`,
          },
        ]),
      };
      const opId = engine.startRead(`Restart application · ${form.registration}`, form.target, {
        end: () => {
          const plan = engine.registerPlan(review, {
            end: () => ({
              result: {
                restarted: 'applied',
                at: new Date().toISOString(),
                receipts: selected.map((row) => ({
                  workload: row.name,
                  namespace: row.namespace,
                  roll: { roll: 'requested' },
                  record: { record: 'recorded' },
                })),
              } as unknown as JsonValue,
            }),
          });
          return { result: { prepare: 'ready', plan } as unknown as JsonValue };
        },
      });
      return traced(opId);
    },
    op_start_app_rotate_credentials_prepare: (args) => {
      const wrapped = (args ?? {}) as { args?: unknown };
      if (typeof wrapped.args !== 'object' || wrapped.args === null) {
        return Promise.reject('invalid args "args": the rotate credentials form is required');
      }
      const f = wrapped.args as Record<string, unknown>;
      const extra = Object.keys(f).filter(
        (key) => !['target', 'registration', 'claim'].includes(key),
      );
      if (extra.length > 0) {
        return Promise.reject(`invalid args "args.${extra[0]}": an unknown field`);
      }
      if (typeof f.target !== 'string' || f.target.length === 0) {
        return Promise.reject('invalid args "args.target": a named target is required');
      }
      if (typeof f.registration !== 'string' || f.registration.length === 0) {
        return Promise.reject(
          'invalid args "args.registration": the selected registration is required',
        );
      }
      if (f.claim !== null && f.claim !== undefined && typeof f.claim !== 'string') {
        return Promise.reject('invalid args "args.claim": must be a string or null');
      }
      const target = f.target;
      const registration = f.registration;
      const claimFilter = typeof f.claim === 'string' ? f.claim.trim() : '';
      if (routedCasesOf(d5, store, target) === null) {
        return Promise.resolve(
          engine.startRead(`Rotate credentials · ${registration}`, target, {
            end: () => ({ error: storeRefused(store, target) }),
          }),
        );
      }
      const demo = REGISTRATIONS[target]?.[registration];
      if (demo === undefined) {
        return Promise.resolve(
          engine.startRead(`Rotate credentials · ${registration}`, target, {
            end: () => ({
              result: {
                prepare: 'refused',
                why: { why: 'missing', selected: registration },
              } as unknown as JsonValue,
            }),
          }),
        );
      }
      const ns = demo.workloads[0]?.namespace ?? 'default';
      const available = [
        {
          name: `${registration}-pg`,
          namespace: ns,
          claimType: 'pg',
          currentPhase: 'Idle',
          prevGeneration: 1,
        },
        {
          name: `${registration}-redis`,
          namespace: ns,
          claimType: 'redis',
          currentPhase: 'Idle',
          prevGeneration: 1,
        },
      ];
      const matched =
        claimFilter === ''
          ? available
          : available.filter(
              (c) =>
                c.name === claimFilter ||
                `${c.claimType}/${c.name}` === claimFilter ||
                c.name.endsWith(`-${claimFilter}`),
            );
      if (matched.length === 0) {
        return Promise.resolve(
          engine.startRead(`Rotate credentials · ${registration}`, target, {
            end: () => ({
              result: {
                prepare: 'refused',
                why: {
                  why: 'no_matching_claim',
                  filter: claimFilter,
                  available: available.map((c) => `${c.name} (${c.claimType})`),
                },
              } as unknown as JsonValue,
            }),
          }),
        );
      }
      const opId = engine.startRead(`Rotate credentials · ${registration}`, target, {
        end: () => {
          const plan = engine.registerPlan(
            {
              class: 'bounded',
              title: `Rotate credentials · ${registration}`,
              target,
              changes: matched.map((c) => ({
                kind: 'ResourceClaim',
                object: `${c.namespace}/${c.name}`,
                action: 'update' as const,
                detail: `${c.claimType} claim (phase: ${c.currentPhase}) — set apprafter.io/rotate-credentials to start zero-downtime rotation`,
              })),
            },
            {
              end: () => ({
                result: {
                  rotated: 'triggered',
                  registration,
                  token: new Date().toISOString(),
                  receipts: matched.map((c) => ({
                    name: c.name,
                    namespace: c.namespace,
                    claimType: c.claimType,
                    outcome: { status: 'triggered' },
                  })),
                } as unknown as JsonValue,
              }),
            },
          );
          return {
            result: {
              prepare: 'ready',
              registration,
              targets: matched,
              plan,
            } as unknown as JsonValue,
          };
        },
      });
      return Promise.resolve(opId);
    },
    // The Rollback confirmation's prepare (WI-1116), behind the same gate —
    // the demo answers from its own deterministic histories (app-rollback.ts),
    // never with a cluster: a target the store does not hold ANSWERS an OpId
    // and fails with the store's own refusal; a registration the demo table
    // does not hold is the completed typed `refused`/`missing`; nothing
    // synced (docs-prod) is the typed `refused`/`not_synced`. Both closed
    // choices are REQUIRED as Rust's serde requires them — the destination's
    // INNER tag exactly `to`, the old `destination`-tagged alias an unknown
    // tag — so a mistyped form is refused as its arguments and starts
    // nothing. A well-formed form resolves against the demo's own facts: a
    // workload choice without a retained digest NEVER silently widens onto
    // the registration (the typed `widened_workload` refusal), and a ready
    // answer HOLDS a REAL BOUNDED review as a plan in this same engine —
    // class `bounded`, so `op_execute` asks NO destructive gesture and runs
    // it ONCE. The run answers the typed receipt — the patch an ACCEPTED
    // REQUEST, the pin PLACED — never a claim that anything synced or moved
    // (a discard, a cancel, a lock or a second dispatch makes it
    // plan_not_found: nothing runs, so nothing was written, exactly as the
    // engine does).
    op_start_app_rollback_prepare: (args) => {
      const parsed = appRollbackArgsOf(args);
      if ('invalid' in parsed) return Promise.reject(parsed.invalid);
      const form = parsed.args;
      const traced = (opId: number) => {
        d5.trace.push({ kind: 'app-rollback-start', id: String(opId) });
        return Promise.resolve(opId);
      };
      if (routedCasesOf(d5, store, form.target) === null) {
        const opId = engine.startRead(`Roll back application · ${form.registration}`, form.target, {
          end: () => ({ error: storeRefused(store, form.target) }),
        });
        return traced(opId);
      }
      const demo = REGISTRATIONS[form.target]?.[form.registration];
      const history = ROLLBACKS[form.target]?.[form.registration];
      const answer =
        demo === undefined
          ? { prepare: 'refused' as const, why: { why: 'missing', selected: form.registration } }
          : history === undefined
            ? {
                prepare: 'refused' as const,
                why: {
                  why: 'not_synced',
                  selected: form.registration,
                  workload: form.scope.scope === 'workload' ? form.scope.workload : null,
                },
              }
            : appRollbackAnswer(form, history, demo.workloads);
      const opId = engine.startRead(`Roll back application · ${form.registration}`, form.target, {
        end: () => {
          if (answer.prepare === 'refused') {
            return { result: answer as unknown as JsonValue };
          }
          const plan = engine.registerPlan(answer.review, {
            end: () => answer.run() as unknown as { result: JsonValue },
          });
          return { result: { prepare: 'ready', plan } as unknown as JsonValue };
        },
      });
      return traced(opId);
    },
    // The Unpin confirmation's prepare (WI-1123), behind the same gate —
    // the demo answers from THIS INSTALL'S live pin facts (app-unpin.ts),
    // never with a cluster: a target the store does not hold ANSWERS an
    // OpId and fails with the store's own refusal; an unknown workload is
    // the completed typed `refused`/`unknown_workload`; a workload with no
    // recorded pin fact is UNMEASURED — the typed
    // `refused`/`unresolvable_pin_ownership`, never proof of a no-pin; the
    // measured not-pinned `api-worker` is the completed
    // `already_unpinned` no-op — NO plan, no handle, nothing runnable.
    // The pinned `api` reviews the REAL release, held as a REAL BOUNDED
    // plan in this same engine — class `bounded`, so `op_execute` asks NO
    // destructive gesture and its run re-resolves the fact at its own
    // door: a handle held beside another confirmed release answers the
    // honest `already_unpinned` receipt, never a second release, and the
    // ONE release moves exactly THIS target + namespace + workload's fact
    // (the WI-1120 readback then answers `not_pinned` beside the UNCHANGED
    // resolved image — the operator reconciles afterwards, and the demo
    // says so by never moving it). The receipt is the generated
    // UnpinExecuted — the release an ACCEPTED REQUEST, never a claim that
    // the annotation disappeared or the images rolled forward. A discard,
    // a cancel, a lock or a second dispatch makes a held plan
    // plan_not_found: nothing runs, exactly as the engine does. A fresh
    // install re-seeds the facts from the immutable table, so every test
    // starts pinned again whatever its order. All three choices are
    // REQUIRED as Rust's serde requires them, so a mistyped form is
    // refused as its arguments and starts nothing.
    op_start_app_unpin_prepare: (args) => {
      const parsed = appUnpinArgsOf(args);
      if ('invalid' in parsed) return Promise.reject(parsed.invalid);
      const form = parsed.args;
      const traced = (opId: number) => {
        d5.trace.push({ kind: 'app-unpin-start', id: String(opId) });
        return Promise.resolve(opId);
      };
      if (routedCasesOf(d5, store, form.target) === null) {
        const opId = engine.startRead(`Un-pin workload · ${form.workload}`, form.target, {
          end: () => ({ error: storeRefused(store, form.target) }),
        });
        return traced(opId);
      }
      const demo = REGISTRATIONS[form.target]?.[form.registration];
      const pinOf = (target: string, namespace: string, workload: string): PinFact => {
        const fact = d5.pins.get(pinKey(target, namespace, workload));
        if (fact === undefined || fact.pin === 'malformed') return { measured: 'unmeasured' };
        if (fact.pin === 'not_pinned') return { measured: 'not_pinned' };
        return {
          measured: 'pinned',
          pin: {
            reference: fact.reference,
            tag: CR_FACTS[pinKey(target, namespace, workload)]?.image?.tag ?? null,
          },
        };
      };
      const answer =
        demo === undefined
          ? {
              prepare: 'refused' as const,
              why: { why: 'missing', selected: form.registration },
            }
          : appUnpinAnswer(
              form,
              demo.workloads,
              (target, namespace, workload) => pinOf(target, namespace, workload),
              (target, namespace, workload) => {
                d5.pins.set(pinKey(target, namespace, workload), { pin: 'not_pinned' });
              },
            );
      const opId = engine.startRead(`Un-pin workload · ${form.workload}`, form.target, {
        end: () => {
          if (answer.prepare !== 'ready') {
            return { result: answer as unknown as JsonValue };
          }
          const plan = engine.registerPlan(answer.review, {
            end: () => answer.run() as unknown as { result: JsonValue },
          });
          return { result: { prepare: 'ready', plan } as unknown as JsonValue };
        },
      });
      return traced(opId);
    },
    op_start_migration_approve_prepare: (args) => {
      const parsed = migrationApproveArgsOf(args);
      if ('invalid' in parsed) return Promise.reject(parsed.invalid);
      const form = parsed.args;
      const traced = (opId: number) => {
        d5.trace.push({ kind: 'migration-approve-start', id: String(opId) });
        return Promise.resolve(opId);
      };
      if (routedCasesOf(d5, store, form.target) === null) {
        const opId = engine.startRead(`Approve migration plan · ${form.name}`, form.target, {
          end: () => ({ error: storeRefused(store, form.target) }),
        });
        return traced(opId);
      }
      const answer = migrationApproveAnswer(
        form,
        (target, namespace, name) => planAnswerFor(target, namespace, name, d5.planPhases),
        (target, namespace, name) => {
          d5.planPhases.set(migrationPlanKey(target, namespace, name), 'approved');
        },
      );
      const opId = engine.startRead(`Approve migration plan · ${form.name}`, form.target, {
        end: () => {
          if (answer.prepare !== 'ready') {
            return { result: answer as unknown as JsonValue };
          }
          const plan = engine.registerPlan(
            answer.review,
            { end: () => answer.run() as unknown as { result: JsonValue } },
            'os',
          );
          return {
            result: { prepare: 'ready', detail: answer.detail, plan } as unknown as JsonValue,
          };
        },
      });
      return traced(opId);
    },
    op_start_migration_reject_prepare: (args) => {
      const parsed = migrationRejectArgsOf(args);
      if ('invalid' in parsed) return Promise.reject(parsed.invalid);
      const form = parsed.args;
      const traced = (opId: number) => {
        d5.trace.push({ kind: 'migration-reject-start', id: String(opId) });
        return Promise.resolve(opId);
      };
      if (routedCasesOf(d5, store, form.target) === null) {
        const opId = engine.startRead(`Reject migration plan · ${form.name}`, form.target, {
          end: () => ({ error: storeRefused(store, form.target) }),
        });
        return traced(opId);
      }
      const answer = migrationRejectAnswer(
        form,
        (target, namespace, name) => planAnswerFor(target, namespace, name, d5.planPhases),
        (target, namespace, name) => {
          d5.planPhases.set(migrationPlanKey(target, namespace, name), 'rejected');
        },
      );
      const opId = engine.startRead(`Reject migration plan · ${form.name}`, form.target, {
        end: () => {
          if (answer.prepare !== 'ready') {
            return { result: answer as unknown as JsonValue };
          }
          const plan = engine.registerPlan(
            answer.review,
            { end: () => answer.run() as unknown as { result: JsonValue } },
            'os',
          );
          return {
            result: { prepare: 'ready', detail: answer.detail, plan } as unknown as JsonValue,
          };
        },
      });
      return traced(opId);
    },
    // The D.6 LOCAL Generate surface (WI-1089), behind the same gate — the
    // demo answers, never with a filesystem or a network: the suggestions
    // answer the demo checkout's own detection beside the shared registry's
    // closed choices (`…/no-lock` honestly detects nothing but the blank
    // fallback); the prepare refuses a shape without its owner `readId` as
    // its arguments, an unknown slug as the typed `unknown_runtime` and
    // `…/exists` as the typed `manifest_exists` — each holding nothing — and
    // otherwise holds a REAL single-use plan in this same engine (the page
    // confirms it once by op_execute; a discard, a cancel, a lock or a
    // second dispatch makes it plan_not_found, exactly as Rust's manager
    // does), whose run answers the typed generate outcome — `done` with the
    // verified facts and the actual gitignore effect, or the truthful
    // partial `written_but_unverified` on `…/-unverified` — writing NO file
    // anywhere.
    add_scaffold_suggest: (args) => {
      const parsed = scaffoldSuggestArgsOf(args);
      if ('invalid' in parsed) return Promise.reject(parsed.invalid);
      d5.trace.push({ kind: 'add-scaffold-suggest', id: String(parsed.readId) });
      const suggestions: LocalScaffoldSuggestions = {
        detected: scaffoldDetectionOf(parsed.folder),
        runtimes: SCAFFOLD_RUNTIMES.map((runtime) => ({ ...runtime })),
        needs: [...SCAFFOLD_NEEDS],
      };
      return Promise.resolve(suggestions);
    },
    add_scaffold_prepare: (args) => {
      const parsed = scaffoldPrepareArgsOf(args);
      if ('invalid' in parsed) return Promise.reject(parsed.invalid);
      d5.trace.push({ kind: 'add-scaffold-prepare', id: String(parsed.readId) });
      return Promise.resolve(scaffoldPrepareAnswer(parsed.form, engine));
    },
    scaffold_prepare: (args) => {
      const parsed = standalonePrepareArgsOf(args);
      if ('invalid' in parsed) return Promise.reject(parsed.invalid);
      d5.trace.push({ kind: 'scaffold-prepare', id: String(parsed.readId) });
      return Promise.resolve(standalonePrepareAnswer(parsed.form, engine));
    },
    notifier_info: (): NotifierInfo => ({
      state: { status: 'running' },
      targets: pulses(store, d5),
    }),
    notifier_set_target: (args) => {
      const { target, enabled } = (args ?? {}) as { target?: string; enabled?: boolean };
      if (target !== undefined) d5.toggles.set(target, Boolean(enabled));
      void emit(PULSE_CHANGED);
      return null;
    },
    inbox_list: (): InboxItem[] => d5.inbox.map((entry) => structuredClone(entry)),
    inbox_mark: (args) => {
      const { ids, read } = (args ?? {}) as { ids?: InboxId[]; read?: boolean };
      const wanted = new Set(ids ?? []);
      for (const entry of d5.inbox) if (wanted.has(entry.id)) entry.read = Boolean(read);
      void emit(INBOX_CHANGED);
      return null;
    },
    inbox_mark_all_read: () => {
      for (const entry of d5.inbox) entry.read = true;
      void emit(INBOX_CHANGED);
      return null;
    },
    ...dataHandlers({
      engine,
      live: (args, answer, kind) =>
        liveRead(d5, store, args, (_cases, target) => answer(target), kind),
      liveNamed: (args, answer, kind) => {
        const parsed = planArgsOf(args);
        if ('invalid' in parsed) return Promise.reject(parsed.invalid);
        return liveRead(
          d5,
          store,
          args,
          (_cases, target) => answer(target, parsed.namespace, parsed.name),
          kind,
        );
      },
      liveByName: (args, answer, kind) => {
        const parsed = readArgs(args);
        if ('invalid' in parsed) return Promise.reject(parsed.invalid);
        const { name } = (args ?? {}) as { name?: unknown };
        if (typeof name !== 'string' || name === '') {
          return Promise.reject('invalid args "name": a credential name is required');
        }
        return liveRead(d5, store, args, (_cases, target) => answer(target, name), kind);
      },
      hasTarget: (target) => routedCasesOf(d5, store, target) !== null,
      storeRefusal: (target) => storeRefused(store, target),
      trace: (kind, id) => {
        d5.trace.push({ kind, id });
      },
    }),
    ...networkingHandlers({
      engine,
      live: (args, answer, kind) =>
        liveRead(
          d5,
          store,
          args,
          (_cases, target) => ({
            reach: { status: 'reached' },
            report: answer(target),
            at: D5_FIXTURES.at,
          }),
          kind,
        ),
      readArgs,
      hasTarget: (target) => routedCasesOf(d5, store, target) !== null,
      storeRefusal: (target) => storeRefused(store, target),
      trace: (kind, id) => {
        d5.trace.push({ kind, id });
      },
    }),
    ...platformOpsHandlers({
      engine,
      overlays,
      trace: (kind, id) => {
        d5.trace.push({ kind, id });
      },
    }),
    ...backupHandlers({
      engine,
      live: (args, answer, kind) =>
        liveRead(
          d5,
          store,
          args,
          (_cases, target) => ({
            reach: { status: 'reached' },
            report: answer(target),
            at: D5_FIXTURES.at,
          }),
          kind,
        ),
      hasTarget: (target) => routedCasesOf(d5, store, target) !== null,
      storeRefusal: (target) => storeRefused(store, target),
      trace: (kind, id) => {
        d5.trace.push({ kind, id });
      },
    }),
  };
  return handlers;
}
