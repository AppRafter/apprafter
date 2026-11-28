// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The D.6 Applications read's IPC surface, frozen as types only (WI-1053): the one method the
// Applications tab calls, over the same live-read discipline as D.5 — the read names its target
// and its own ReadId, and answers the read's LiveRead. A command refusal (the lock, a quitting
// app, the startup fence, an unowned read id, a cancel) rejects; a READ that failed — an unknown
// target among them — is not a rejection at all, it answers its Core-classified reach with no
// report, never an empty table; a healthy empty list is `[]`, never null. This module itself
// runs nothing — no invoke, no Channel, no registration; `D6Api` is the pure type declaration
// `api.ts`'s `appList` implements, and no application startup path imports this module.
import type { AppListRow } from './generated/AppListRow';
import type { LiveRead } from './generated/LiveRead';
import type { ReadId } from './generated/ReadId';

/** The D.6 read's methods, signatures only (WI-1053): `api.ts` implements this. */
export interface D6Api {
  /**
   * One target's whole `app list` read: the fixed managed-`apps` registration rows,
   * in the order the cluster listed them. A healthy empty list is `[]`; a failed
   * read answers its Core-classified reach with no report.
   */
  appList(target: string, readId: ReadId): Promise<LiveRead<AppListRow[]>>;
}

// --- Compile-only witnesses. Type facts, erased before any run: the project's own
// `tsc --noEmit` is the proof, a passing `bun test` says nothing about them.

export type Equal<X, Y> =
  (<T>() => T extends X ? 1 : 2) extends <T>() => T extends Y ? 1 : 2 ? true : false;
export type Expect<T extends true> = T;

export type D6ApiHasExactlyTheAppListMethod = Expect<Equal<keyof D6Api, 'appList'>>;
export type AppListTakesTargetAndReadId = Expect<
  Equal<Parameters<D6Api['appList']>, [target: string, readId: ReadId]>
>;
export type AppListAnswersTheRowList = Expect<
  Equal<ReturnType<D6Api['appList']>, Promise<LiveRead<AppListRow[]>>>
>;
export type GeneratedReadIdsAreBareNumbers = Expect<Equal<ReadId, number>>;
