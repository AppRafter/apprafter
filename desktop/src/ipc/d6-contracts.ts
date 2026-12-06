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

import type { AddSourceRead } from './generated/AddSourceRead';
import type { AppAddForm } from './generated/AppAddForm';
import type { AppListRow } from './generated/AppListRow';
import type { LiveRead } from './generated/LiveRead';
import type { LocalScaffoldArgs } from './generated/LocalScaffoldArgs';
import type { LocalScaffoldPlanned } from './generated/LocalScaffoldPlanned';
import type { LocalScaffoldSuggestions } from './generated/LocalScaffoldSuggestions';
import type { NamedRegistration } from './generated/NamedRegistration';
import type { OpId } from './generated/OpId';
import type { ReadId } from './generated/ReadId';
import type { SelectedValidation } from './generated/SelectedValidation';
import type { StandaloneScaffoldArgs } from './generated/StandaloneScaffoldArgs';
import type { StandaloneScaffoldPlanned } from './generated/StandaloneScaffoldPlanned';
import type { UnhealthyAck } from './generated/UnhealthyAck';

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

/**
 * The application-open start's arguments (WI-1070), as Rust's command reads them:
 * the exact named registration of one named target, the optional workload pick,
 * the optional remote and local port overrides (Rust's own CLI defaults when
 * `null`), and the optional unhealthy acknowledgment — the facts a screen showed,
 * which Rust re-checks against its own fresh read before honouring. `openBrowser`
 * is the browser-on-ready choice: omitted or `false` is forward only; an
 * explicit `true` opens exactly `http://localhost:<the validated numeric port>`
 * once, on the ready fact, natively in Rust — no URL is ever sent or received
 * here, and a failed launch is one warning on the operation while the forward
 * stays alive.
 */
export interface AppOpenArgs {
  target: string;
  registration: string;
  workload: string | null;
  containerPort: number | null;
  localPort: number | null;
  ack: UnhealthyAck | null;
  openBrowser?: boolean;
}

/** The D.6 methods, signatures only (WI-1053, WI-1057, WI-1065, WI-1070): `api.ts` implements this. */
export interface D6Api {
  /**
   * One target's whole `app list` read (WI-1158): the registration rows the named
   * READ scope answers — the AppProject allow-list (`project`, default `apps` when
   * omitted), the all-projects drop (`allProjects`), and the managed-label drop
   * (`allManaged`) — in the order the cluster listed them. The scope is READ ONLY:
   * it selects the rows, never a write. A healthy empty list is `[]`; a failed read
   * answers its Core-classified reach with no report.
   */
  appList(
    target: string,
    project: string | undefined,
    allProjects: boolean | undefined,
    allManaged: boolean | undefined,
    readId: ReadId,
  ): Promise<LiveRead<AppListRow[]>>;
  /**
   * One exact named registration's whole status (WI-1057; WI-1158): the whole typed
   * answer, `missing` a reached answer and a partial child read riding the report.
   * The workload pick is `null` when the screen asks for the registration alone, and
   * the optional scope arguments are the visibility the row's list was read under —
   * the drill-in runs under the SAME filters (default `apps`/managed when omitted).
   */
  appStatus(
    target: string,
    registration: string,
    workload: string | null,
    project: string | undefined,
    allProjects: boolean | undefined,
    allManaged: boolean | undefined,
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
  /**
   * The Add wizard's one local source inspection (WI-1081): the chosen folder
   * and its optional remote select the read (`null` is Rust's `origin` default),
   * owned by the page's `readId`. The whole typed answer moves — `git`'s
   * suggestion (or its typed unavailable) beside the manifest's verdict (or its
   * typed unavailable), each half kept apart so one side's absence never erases
   * the other's facts. The read answers about a folder, never a cluster: no
   * reach, no receipt. A cancel, the lock, a quitting app, the startup fence or
   * an unowned read id rejects; `missing` (and only it) may offer a scaffold.
   */
  addSourceInspect(path: string, remote: string | null, readId: ReadId): Promise<AddSourceRead>;
  /**
   * The Validate door's one local read (WI-1131): the explicitly selected
   * folder or `.cue` file IS the whole ask, owned by the page's `readId` —
   * no target, no remote, no manifest body. The typed verdict moves whole:
   * `missing`, `unreadable` with its typed why, `valid` with the selection's
   * scope facts and the workload roster, `invalid` with the exact
   * diagnostics (one element per finding, line breaks intact). The read
   * answers about a folder, never a cluster: no reach, no receipt. A cancel,
   * the lock, a quitting app, the startup fence or an unowned read id
   * rejects; a missing `cue` is the established toolchain refusal, never an
   * invalid verdict.
   */
  appValidate(path: string, readId: ReadId): Promise<SelectedValidation>;
  /**
   * Open (forward) one exact named registration on one named target (WI-1070):
   * the operation lifecycle — the answer is the OpId to follow (`opSubscribe`)
   * and stop (`opCancel`; the stop kills the child's whole tree and ends the
   * operation cancelled). The child's output arrives as per-stream Output
   * events (text, never parsed); the ONE readiness fact arrives as the typed
   * `ready` event carrying the generated `OpenReady` — the numeric loopback
   * port actually bound and the resolution it hangs off — only while the
   * operation runs, and the terminal event is the authority that clears it.
   * The finished outcome carries the typed `AppOpen`: a conditional refusal
   * (`unhealthy` among the whys, with the fresh facts to acknowledge and
   * re-ask with) is a completed typed answer, an early or nonzero child exit
   * fails the operation, and the stop is the cancelled end.
   */
  opStartAppOpen(args: AppOpenArgs): Promise<OpId>;
  /**
   * Prepare the Add wizard's registration on one exact named target (WI-1085):
   * the operation lifecycle — the answer is the OpId to follow (`opSubscribe`)
   * and stop (`opCancel`). The finished outcome carries the typed
   * `AppAddPrepared`: `ready` holds the bounded review (the generated
   * `PlanView`) the page confirms ONCE by `opExecute` on its own `plan.opId`,
   * and every other arm (`refused`, `invalid`, `unreachable`,
   * `probe_unavailable`) is a typed end with nothing applied. The arguments are
   * exactly the user-editable form (generated/AppAddForm); nothing about the
   * registration is accepted back from the page, and a second caller-supplied
   * manifest cannot exist.
   */
  opStartAppAddPrepare(args: AppAddForm): Promise<OpId>;
  /**
   * The Add wizard's ONE shared runtime detection of the chosen folder beside
   * the shared registry's closed choices (WI-1089): the folder's own
   * detection (slug, confidence, marker) beside every preset's slug and
   * display and the closed `--needs` set, one answer. Read-only folder facts,
   * never a cluster; `readId` names the ask's owner.
   */
  addScaffoldSuggest(folder: string, readId: ReadId): Promise<LocalScaffoldSuggestions>;
  /**
   * Prepare the LOCAL Generate against ONE selected folder (WI-1089) and HOLD
   * it: `ready` holds the reviewed facts (the exact bytes, the destination,
   * the reviewed `.gitignore` effect) beside the held plan the page confirms
   * ONCE by `opExecute` on its own `plan.view.opId`; every refusal
   * (`unknown_runtime`, Core's `project_missing` / `manifest_exists` / …) is
   * a typed end with nothing held and nothing touched. The arguments are
   * exactly the page's wizard choices (generated/LocalScaffoldArgs) plus the
   * owner `readId` — no manifest body, destination path or gitignore effect
   * is ever accepted back from the page.
   */
  addScaffoldPrepare(args: LocalScaffoldArgs, readId: ReadId): Promise<LocalScaffoldPlanned>;
  /**
   * Prepare the STANDALONE scaffold against ONE explicitly chosen folder
   * (WI-1134) — the desktop twin of `apprafter app scaffold` — and HOLD it:
   * `ready` holds the reviewed facts (the exact NEW bytes, the reviewed
   * replacement's path and size, the reviewed legacy module's relative
   * paths, the reviewed `.gitignore` effect) beside the held plan the page
   * confirms ONCE by `opExecute` on its own `plan.view.opId`; every refusal
   * (`unknown_runtime`, Core's `project_missing` / `manifest_exists` /
   * `nothing_to_replace` / `legacy_module_symlink` / …) is a typed end with
   * nothing held and nothing touched. The caller's closed Create/Replace
   * intent rides the arguments and is never widened. The arguments are
   * exactly the page's choices (generated/StandaloneScaffoldArgs) plus the
   * owner `readId` — no manifest body, destination path, replacement fact or
   * gitignore effect is ever accepted back from the page, and no old-file
   * bytes, identities or digests ever cross. The real client is
   * `api.ts`'s `scaffoldPrepare`; the operation's finished outcome is the
   * core's own `generated/StandaloneScaffoldGenerated`, carried whole.
   */
  scaffoldPrepare(args: StandaloneScaffoldArgs, readId: ReadId): Promise<StandaloneScaffoldPlanned>;
}

// --- Compile-only witnesses. Type facts, erased before any run: the project's own
// `tsc --noEmit` is the proof, a passing `bun test` says nothing about them.

export type Equal<X, Y> =
  (<T>() => T extends X ? 1 : 2) extends <T>() => T extends Y ? 1 : 2 ? true : false;
export type Expect<T extends true> = T;

export type D6ApiHasExactlyTheTwoReadsAndTheThreeStarts = Expect<
  Equal<
    keyof D6Api,
    | 'appList'
    | 'appStatus'
    | 'addSourceInspect'
    | 'appValidate'
    | 'opStartAppLogs'
    | 'opStartAppOpen'
    | 'opStartAppAddPrepare'
    | 'addScaffoldSuggest'
    | 'addScaffoldPrepare'
    | 'scaffoldPrepare'
  >
>;
export type AppListTakesTargetItsScopeAndReadId = Expect<
  Equal<
    Parameters<D6Api['appList']>,
    [
      target: string,
      project: string | undefined,
      allProjects: boolean | undefined,
      allManaged: boolean | undefined,
      readId: ReadId,
    ]
  >
>;
export type AppListAnswersTheRowList = Expect<
  Equal<ReturnType<D6Api['appList']>, Promise<LiveRead<AppListRow[]>>>
>;
export type AppStatusTakesItsSelectorsScopeAndReadId = Expect<
  Equal<
    Parameters<D6Api['appStatus']>,
    [
      target: string,
      registration: string,
      workload: string | null,
      project: string | undefined,
      allProjects: boolean | undefined,
      allManaged: boolean | undefined,
      readId: ReadId,
    ]
  >
>;
export type AppStatusAnswersTheWholeRegistration = Expect<
  Equal<ReturnType<D6Api['appStatus']>, Promise<LiveRead<NamedRegistration>>>
>;
export type AddSourceInspectTakesPathRemoteAndReadId = Expect<
  Equal<
    Parameters<D6Api['addSourceInspect']>,
    [path: string, remote: string | null, readId: ReadId]
  >
>;
export type AddSourceInspectAnswersTheWholeTypedReport = Expect<
  Equal<ReturnType<D6Api['addSourceInspect']>, Promise<AddSourceRead>>
>;
export type AppValidateTakesPathAndReadId = Expect<
  Equal<Parameters<D6Api['appValidate']>, [path: string, readId: ReadId]>
>;
export type AppValidateAnswersTheWholeTypedVerdict = Expect<
  Equal<ReturnType<D6Api['appValidate']>, Promise<SelectedValidation>>
>;
export type AppLogsStartTakesItsArgsObject = Expect<
  Equal<Parameters<D6Api['opStartAppLogs']>, [args: AppLogsArgs]>
>;
export type AppLogsStartAnswersTheOperationId = Expect<
  Equal<ReturnType<D6Api['opStartAppLogs']>, Promise<OpId>>
>;
export type AppOpenStartTakesItsArgsObject = Expect<
  Equal<Parameters<D6Api['opStartAppOpen']>, [args: AppOpenArgs]>
>;
export type AppOpenStartAnswersTheOperationId = Expect<
  Equal<ReturnType<D6Api['opStartAppOpen']>, Promise<OpId>>
>;
export type AppAddPrepareTakesItsFormObject = Expect<
  Equal<Parameters<D6Api['opStartAppAddPrepare']>, [args: AppAddForm]>
>;
export type AppAddPrepareAnswersTheOperationId = Expect<
  Equal<ReturnType<D6Api['opStartAppAddPrepare']>, Promise<OpId>>
>;
export type AddScaffoldSuggestTakesFolderAndItsOwnerReadId = Expect<
  Equal<Parameters<D6Api['addScaffoldSuggest']>, [folder: string, readId: ReadId]>
>;
export type AddScaffoldSuggestAnswersTheSuggestionsEnvelope = Expect<
  Equal<ReturnType<D6Api['addScaffoldSuggest']>, Promise<LocalScaffoldSuggestions>>
>;
export type AddScaffoldPrepareTakesItsFormAndItsOwnerReadId = Expect<
  Equal<Parameters<D6Api['addScaffoldPrepare']>, [args: LocalScaffoldArgs, readId: ReadId]>
>;
export type AddScaffoldPrepareAnswersTheTypedPlanned = Expect<
  Equal<ReturnType<D6Api['addScaffoldPrepare']>, Promise<LocalScaffoldPlanned>>
>;
export type ScaffoldPrepareTakesItsClosedIntentAndChoicesAndItsOwnerReadId = Expect<
  Equal<Parameters<D6Api['scaffoldPrepare']>, [args: StandaloneScaffoldArgs, readId: ReadId]>
>;
export type ScaffoldPrepareAnswersTheTypedPlanned = Expect<
  Equal<ReturnType<D6Api['scaffoldPrepare']>, Promise<StandaloneScaffoldPlanned>>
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

export const probeAddSourceInspectNeedsEveryArgument = (api: D6Api): Promise<AddSourceRead> =>
  // @ts-expect-error an inspection without its folder (or id) is not the command
  api.addSourceInspect('/picked/repo');

export const probeAddSourceInspectRemoteIsANameOrNull = (api: D6Api): Promise<AddSourceRead> =>
  api.addSourceInspect(
    '/picked/repo',
    // @ts-expect-error the remote is a name or null, never a number
    7,
    21,
  );

export const probeAppValidateNeedsEveryArgument = (api: D6Api): Promise<SelectedValidation> =>
  // @ts-expect-error a validation without its selected source (or id) is not the command
  api.appValidate('/picked/landing');

export const probeAppValidateSelectionIsAPath = (api: D6Api): Promise<SelectedValidation> =>
  api.appValidate(
    // @ts-expect-error the selected source is a path, never a number
    7,
    311,
  );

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

export const probeAppOpenStartNeedsItsWholeArgsObject = (api: D6Api): Promise<OpId> =>
  // @ts-expect-error an open start without its arguments object is not the command
  api.opStartAppOpen();

export const probeAppOpenBrowserIsABoolean = (api: D6Api): Promise<OpId> =>
  api.opStartAppOpen({
    target: 'fixture-prod',
    registration: 'web-prod',
    workload: null,
    containerPort: null,
    localPort: null,
    ack: null,
    // @ts-expect-error openBrowser is a boolean, never a string
    openBrowser: 'yes',
  });

export const probeAppOpenAckIsTheTypedPair = (api: D6Api): Promise<OpId> =>
  api.opStartAppOpen({
    target: 'fixture-prod',
    registration: 'web-prod',
    workload: null,
    containerPort: null,
    localPort: null,
    // @ts-expect-error the acknowledgment is the typed sync/health pair, never a string
    ack: 'continue anyway',
    openBrowser: false,
  });

export const probeAppAddPrepareNeedsItsWholeForm = (api: D6Api): Promise<OpId> =>
  // @ts-expect-error a prepare without its form object is not the command
  api.opStartAppAddPrepare();

export const probeAppAddPrepareFormNeedsEveryEditableField = (api: D6Api): Promise<OpId> =>
  api.opStartAppAddPrepare({
    target: 'fixture-prod',
    repoUrl: 'https://git.example.com/org/web',
    revision: 'main',
    directory: 'apps/web',
    logicalName: 'web',
    project: 'apps',
    namespace: 'web-prod-ns',
    env: null,
    gate: 'present',
    skipGitCheck: false,
    // @ts-expect-error the form carries no caller-supplied manifest, plan or provenance
    manifest: '{"kind":"Application"}',
  });

export const probeAddScaffoldSuggestNeedsItsOwnerReadId = (
  api: D6Api,
): Promise<LocalScaffoldSuggestions> =>
  // @ts-expect-error a suggestions ask without its owner readId is not the command
  api.addScaffoldSuggest('/picked/landing');

export const probeAddScaffoldPrepareNeedsItsOwnerReadId = (
  api: D6Api,
): Promise<LocalScaffoldPlanned> =>
  api.addScaffoldPrepare(
    {
      folder: '/picked/landing',
      runtimeSlug: 'bun',
      name: 'demo',
      namespace: 'demo-ns',
      needs: ['pg'],
    },
    // @ts-expect-error the owner readId is required, never optional
    undefined,
  );

export const probeAddScaffoldPrepareAcceptsNoManifestBody = (
  api: D6Api,
): Promise<LocalScaffoldPlanned> =>
  api.addScaffoldPrepare(
    {
      folder: '/picked/landing',
      runtimeSlug: 'bun',
      name: 'demo',
      namespace: 'demo-ns',
      needs: ['pg'],
      // @ts-expect-error the choices are the only input: no manifest body, no destination, no gitignore effect
      manifestContent: 'package apprafter\n',
    },
    411,
  );
