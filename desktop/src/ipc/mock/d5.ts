// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The D.5 commands' mock (WI-813): every one of the eleven answers from in-memory state, behind
// index.ts's lock gate — never a default always-success. The three live reads answer the
// generated Core fixtures (`d5-fixtures.ts`: prod-eu the measured/healthy cases, staging the
// honest absences, an unknown target the store's own refusal), and a live read is genuinely
// cancellable while in flight: `read_cancel` trips the page's own read id, as Rust's reservation
// does, and a duplicate active id is refused without replacing the original. The D.6 app list
// (WI-1053) rides the same live-read machinery, its rows the demo cluster's own honest table.
// The node status read runs the existing operation lifecycle (`engine.startRead`), its finished
// Outcome a generated node answer. The notifier and the inbox keep the mock's own small honest
// state — pulses that have never been read say so (null reach, null times, unknown health), the
// inbox starts with its two demo entries, and marks and toggles really persist for the session.
import { emit } from '@tauri-apps/api/event';
import type { AppListRow } from '../generated/AppListRow';
import { CORE_ERROR_CODES } from '../generated/core-errors';
import { DESKTOP_ERROR_CODES } from '../generated/errors';
import { INBOX_CHANGED, PULSE_CHANGED } from '../generated/events';
import { D5_FIXTURES } from '../generated/fixtures/d5-reports';
import type { InboxId } from '../generated/InboxId';
import type { InboxItem } from '../generated/InboxItem';
import type { NotifierInfo } from '../generated/NotifierInfo';
import type { JsonValue } from '../generated/serde_json/JsonValue';
import type { TargetPulse } from '../generated/TargetPulse';
import type { UiError } from '../generated/UiError';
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
import type { Handler, MockOps } from './ops';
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
    kind: 'status' | 'top' | 'platform' | 'apps' | 'read-cancel' | 'node-start';
    id: string;
  }[];
  /** Which read kinds wait for the harness instead of answering on their macrotask. */
  readonly holdReads: ReadonlySet<'status' | 'top' | 'platform' | 'apps'>;
  /** The harness's per-target case override; genuine pack answers, routed, never rebuilt. */
  readonly cases: Map<string, Cases>;
  /** One target's notification preference; absent is enabled, as Rust's default-on. */
  readonly toggles: Map<string, boolean>;
  /** The session's inbox entries, newest first. */
  readonly inbox: InboxItem[];
  /** The next inbox id, for a demo append. */
  nextInboxId: number;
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
  kind: 'status' | 'top' | 'platform' | 'apps',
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
    },
    {
      name: 'docs-prod',
      env: null,
      destinationNamespace: 'docs',
      workloads: null,
      repo: null,
      sync: null,
      health: { source: 'registration', status: null },
    },
  ],
};

/** The named target's registration rows, cloned so a caller cannot mutate the table. */
const appRows = (target: string): AppListRow[] => structuredClone(APP_ROWS[target] ?? []);

/** The mock's D.5 command handlers, over the ops engine and the target store. */
export function d5Handlers(
  engine: MockOps,
  store: MockStore,
  holdReads: readonly ('status' | 'top' | 'platform' | 'apps')[] = [],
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
  };
  current = d5;

  const targetOf = (args: unknown): string | null => {
    const { target } = (args ?? {}) as { target?: string };
    return target ?? null;
  };

  const handlers: Record<string, Handler> = {
    cluster_status: (args) =>
      liveRead(d5, store, args, (cases) => statusFixture(cases.status), 'status'),
    cluster_top: (args) => liveRead(d5, store, args, (cases) => topFixture(cases.top), 'top'),
    platform_show: (args) =>
      liveRead(d5, store, args, (cases) => platformFixture(cases.platform), 'platform'),
    // The D.6 app list (WI-1053) rides the same shared machinery: the page's
    // read id, the duplicate refusal, `read_cancel`, and the lock/quit
    // cancellation are all the liveRead discipline the other three reads use.
    // Its rows do not come from the generated per-kind fixture ids; the demo
    // table above answers as the envelope's report, at the pack's receipt epoch,
    // and an unknown target refuses as itself.
    app_list: (args) =>
      liveRead(
        d5,
        store,
        args,
        (_cases, target) => ({
          reach: { status: 'reached' },
          report: appRows(target),
          at: D5_FIXTURES.at,
        }),
        'apps',
      ),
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
  };
  return handlers;
}
