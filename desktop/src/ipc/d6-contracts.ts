// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The D.6 Applications reads' IPC surface, frozen as types only (WI-1053, WI-1057; the
// application-logs start joins in WI-1065): the two read methods the Applications tab
// calls, over the same live-read discipline as D.5 — each read names its target and its
// own ReadId, and answers the read's LiveRead. A command refusal (the lock, a quitting
// app, the startup fence, an unowned read id, a cancel) rejects; a READ that failed — an
// unknown target among them — is not a rejection at all, it answers its Core-classified
// reach with no report, never an empty table; a healthy empty list is `[]`, never null.
// The logs start (WI-1065) is the OPERATION lifecycle instead: it answers the OpId the
// page follows (`opSubscribe`) and stops (`opCancel`), exactly like `opStartNodeStatus`.
// This module itself runs nothing — no invoke, no Channel, no registration; `D6Api` is
// the pure type declaration `api.ts`'s `appList`, `appStatus` and `opStartAppLogs`
// implement, and no application startup path imports this module at runtime (api.ts's
// import is `import type`, erased before any run).

import type { AppListRow } from './generated/AppListRow';
import type { LiveRead } from './generated/LiveRead';
import type { NamedRegistration } from './generated/NamedRegistration';
import type { OpId } from './generated/OpId';
import type { ReadId } from './generated/ReadId';

/**
 * The application-logs start's arguments (WI-1065), as Rust's command reads them:
 * the exact named registration of one named target, the optional workload and pod
 * picks and container, whether the stream follows, and the tail (`< 0` omits the
 * flag, as the CLI's own default does). Every field rides the invoke.
 */
export interface AppLogsArgs {
  target: string;
  registration: string;
  workload: string | null;
  pod: string | null;
  follow: boolean;
  tail: number;
  container: string | null;
}

/** The D.6 methods, signatures only (WI-1053, WI-1057, WI-1065): `api.ts` implements this. */
export interface D6Api {
  /**
   * One target's whole `app list` read: the fixed managed-`apps` registration rows,
   * in the order the cluster listed them. A healthy empty list is `[]`; a failed
   * read answers its Core-classified reach with no report.
   */
  appList(target: string, readId: ReadId): Promise<LiveRead<AppListRow[]>>;
  /**
   * One exact named registration's whole status (WI-1057): the whole typed answer,
   * `missing` a reached answer and a partial child read riding the report. The
   * workload pick is `null` when the screen asks for the registration alone.
   */
  appStatus(
    target: string,
    registration: string,
    workload: string | null,
    readId: ReadId,
  ): Promise<LiveRead<NamedRegistration>>;
  /**
   * Stream one exact named registration's logs on one named target (WI-1065):
   * the operation lifecycle — the answer is the OpId to follow (`opSubscribe`)
   * and stop (`opCancel`; the stop ends the operation cancelled). The streamed
   * bytes arrive as per-stream Output events; the finished outcome carries the
   * typed `AppLogs` — a `refused` start is a completed typed answer, a nonzero
   * (or signalled) child exit ends the operation `failed` with the existing
   * kubectl error, and a successful empty stream is still `ran` with zero counts.
   */
  opStartAppLogs(args: AppLogsArgs): Promise<OpId>;
}

// --- Compile-only witnesses. Type facts, erased before any run: the project's own
// `tsc --noEmit` is the proof, a passing `bun test` says nothing about them.

export type Equal<X, Y> =
  (<T>() => T extends X ? 1 : 2) extends <T>() => T extends Y ? 1 : 2 ? true : false;
export type Expect<T extends true> = T;

export type D6ApiHasExactlyTheTwoReadsAndTheLogsStart = Expect<
  Equal<keyof D6Api, 'appList' | 'appStatus' | 'opStartAppLogs'>
>;
export type AppListTakesTargetAndReadId = Expect<
  Equal<Parameters<D6Api['appList']>, [target: string, readId: ReadId]>
>;
export type AppListAnswersTheRowList = Expect<
  Equal<ReturnType<D6Api['appList']>, Promise<LiveRead<AppListRow[]>>>
>;
export type AppStatusTakesItsSelectorsTargetRegistrationWorkloadAndReadId = Expect<
  Equal<
    Parameters<D6Api['appStatus']>,
    [target: string, registration: string, workload: string | null, readId: ReadId]
  >
>;
export type AppStatusAnswersTheWholeRegistration = Expect<
  Equal<ReturnType<D6Api['appStatus']>, Promise<LiveRead<NamedRegistration>>>
>;
export type AppLogsStartTakesItsArgsObject = Expect<
  Equal<Parameters<D6Api['opStartAppLogs']>, [args: AppLogsArgs]>
>;
export type AppLogsStartAnswersTheOperationId = Expect<
  Equal<ReturnType<D6Api['opStartAppLogs']>, Promise<OpId>>
>;
export type GeneratedReadIdsAreBareNumbers = Expect<Equal<ReadId, number>>;
export type GeneratedOpIdsAreBareNumbers = Expect<Equal<OpId, number>>;

// --- Cold negative witnesses: never invoked, imported by nothing that runs. Each directive
// silences exactly one error the frozen surface must keep raising; loosening the surface turns
// the directive unused, and `tsc --noEmit` then fails with TS2578.

export const probeAppStatusNeedsEverySelector = (
  api: D6Api,
): Promise<LiveRead<NamedRegistration>> =>
  // @ts-expect-error a status read without its workload pick (or id) is not the command
  api.appStatus('fixture-prod', 'web-prod');

export const probeAppStatusWorkloadIsANameOrNull = (
  api: D6Api,
): Promise<LiveRead<NamedRegistration>> =>
  // @ts-expect-error the workload pick is a name or null, never a number
  api.appStatus('fixture-prod', 'web-prod', 7, 1);

export const probeAppLogsStartNeedsItsWholeArgsObject = (api: D6Api): Promise<OpId> =>
  // @ts-expect-error a logs start without its arguments object is not the command
  api.opStartAppLogs();

export const probeAppLogsFollowIsABoolean = (api: D6Api): Promise<OpId> =>
  api.opStartAppLogs({
    target: 'fixture-prod',
    registration: 'web-prod',
    workload: null,
    pod: null,
    // @ts-expect-error follow is a boolean, never a string
    follow: 'yes',
    tail: 100,
    container: null,
  });
