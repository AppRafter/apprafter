// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Add-application wizard's draft (WI-1082): the two steps' fields as the operator
// leaves them, who set each value, and the state of the one checkout read. Pure — the
// component runs the port and carries the generations; this module only decides what a
// late answer may touch. The rules the tests hold:
//
//  · A field the operator typed (`origin: 'operator'`) is never overwritten by facts.
//    Every other field takes the read's fact — present as observed, absent as blank — so
//    a checkout's answers never survive as the next checkout's defaults: switching the
//    folder or the source kind, an answer with the fact absent, and a read that could
//    not run all clear what was observed, and keep what was typed.
//  · Every mode change (source kind, checkout path, a new read) raises the generation.
//    An answer whose generation is not the draft's current one is dropped whole: a slow
//    read of a path the operator left, or of a branch the wizard switched away from,
//    lands nowhere — never on the fields, never on the read's shown state.
//  · Steps, choices and text never call anything: transitions end in state, and the
//    transport values are built only at Review (`model.ts`'s `reviewArgsOf`).
import type {
  AppProject,
  CheckoutFacts,
  CheckoutUnavailableWhy,
  CoverageGate,
  FieldDraft,
  SourceKind,
} from './model';

/** One checkout read's shown state, bound to the path it asked about. */
export type InspectState =
  | { readonly status: 'idle' }
  | { readonly status: 'running'; readonly path: string }
  | { readonly status: 'facts'; readonly path: string; readonly facts: CheckoutFacts }
  | {
      readonly status: 'unavailable';
      readonly path: string;
      readonly why: CheckoutUnavailableWhy;
      readonly detail: string | null;
    };

export interface AddAppDraft {
  readonly step: 0 | 1;
  readonly sourceKind: SourceKind;
  readonly repoUrl: FieldDraft;
  readonly revision: FieldDraft;
  readonly sourcePath: FieldDraft;
  readonly logicalName: FieldDraft;
  readonly namespace: FieldDraft;
  readonly env: FieldDraft;
  readonly project: AppProject;
  readonly gate: CoverageGate;
  /** The checkout directory the local branch reads, as typed. */
  readonly localPath: string;
  readonly inspection: InspectState;
  /** Raised by every mode change; an answer of another generation is dropped. */
  readonly generation: number;
}

export type DraftField =
  | 'repoUrl'
  | 'revision'
  | 'sourcePath'
  | 'logicalName'
  | 'namespace'
  | 'env';

export type AddAppAction =
  | { readonly type: 'go'; readonly step: 0 | 1 }
  | { readonly type: 'sourceKind'; readonly value: SourceKind; readonly generation: number }
  | { readonly type: 'text'; readonly field: DraftField; readonly value: string }
  | { readonly type: 'project'; readonly value: AppProject }
  | { readonly type: 'gate'; readonly value: CoverageGate }
  | { readonly type: 'localPath'; readonly value: string; readonly generation: number }
  | { readonly type: 'inspectStart'; readonly path: string; readonly generation: number }
  | {
      readonly type: 'inspectFacts';
      readonly path: string;
      readonly generation: number;
      readonly facts: CheckoutFacts;
    }
  | {
      readonly type: 'inspectUnavailable';
      readonly path: string;
      readonly generation: number;
      readonly why: CheckoutUnavailableWhy;
      readonly detail: string | null;
    };

const blank: FieldDraft = { text: '', origin: 'untouched' };

/** A fresh wizard: explicit remote source, everything else empty, nothing observed. */
export function initialAddAppDraft(): AddAppDraft {
  return {
    step: 0,
    sourceKind: 'remote',
    repoUrl: blank,
    revision: blank,
    sourcePath: blank,
    logicalName: blank,
    namespace: blank,
    env: blank,
    project: 'apps',
    gate: 'present',
    localPath: '',
    inspection: { status: 'idle' },
    generation: 0,
  };
}

/**
 * One accepted answer: the read's shown state, then the prefill — every field the
 * operator has not typed takes THIS checkout's fact, present as observed, absent as
 * blank. Nothing of the previous checkout survives an answer of the new one.
 */
function applyFacts(state: AddAppDraft, path: string, facts: CheckoutFacts): AddAppDraft {
  const take = (draft: FieldDraft, fact: string | null): FieldDraft =>
    draft.origin === 'operator'
      ? draft
      : fact === null
        ? blank
        : { text: fact, origin: 'observed' };
  return {
    ...state,
    inspection: { status: 'facts', path, facts },
    repoUrl: take(state.repoUrl, facts.repoUrl),
    revision: take(state.revision, facts.revision),
    // The checkout's path in its repository IS the source directory's observed fact
    // (the core renders it relative to the work-tree root).
    sourcePath: take(state.sourcePath, facts.relativePath),
    logicalName: take(state.logicalName, facts.name),
  };
}

/**
 * What the last read observed is dropped — on a folder or source-kind change, and on an
 * accepted read that found no facts or could not run: those values are facts about a
 * checkout this wizard no longer shows, never defaults for the next one. Typed fields
 * stand; untouched fields stay untouched.
 */
function forgetObserved(state: AddAppDraft): AddAppDraft {
  const drop = (draft: FieldDraft): FieldDraft => (draft.origin === 'observed' ? blank : draft);
  return {
    ...state,
    repoUrl: drop(state.repoUrl),
    revision: drop(state.revision),
    sourcePath: drop(state.sourcePath),
    logicalName: drop(state.logicalName),
  };
}

export function wizardReducer(state: AddAppDraft, action: AddAppAction): AddAppDraft {
  switch (action.type) {
    case 'go':
      return { ...state, step: action.step };
    case 'sourceKind':
      // A switch retires any in-flight read (its generation is over), puts the read's
      // panel away, and drops what the old branch had observed: those were facts about
      // the checkout the operator just left, not defaults for what they chose.
      return forgetObserved({
        ...state,
        sourceKind: action.value,
        generation: action.generation,
        inspection: { status: 'idle' },
      });
    case 'text':
      return { ...state, [action.field]: { text: action.value, origin: 'operator' } };
    case 'project':
      return { ...state, project: action.value };
    case 'gate':
      return { ...state, gate: action.value };
    case 'localPath':
      // Every edit retires what is in flight for the old path, puts the old read's own
      // state away with it, and drops the old checkout's observed values: what is shown
      // belongs to a path that no longer is.
      return forgetObserved({
        ...state,
        localPath: action.value,
        generation: action.generation,
        inspection: { status: 'idle' },
      });
    case 'inspectStart':
      return {
        ...state,
        generation: action.generation,
        inspection: { status: 'running', path: action.path },
      };
    case 'inspectFacts':
      // A late answer of a retired generation lands nowhere at all.
      if (action.generation !== state.generation) return state;
      return applyFacts(state, action.path, action.facts);
    case 'inspectUnavailable':
      if (action.generation !== state.generation) return state;
      // A read that found no facts and one that could not run both leave nothing
      // observed standing: the wizard asks for hand entry instead.
      return forgetObserved({
        ...state,
        inspection: {
          status: 'unavailable',
          path: action.path,
          why: action.why,
          detail: action.detail,
        },
      });
  }
}
