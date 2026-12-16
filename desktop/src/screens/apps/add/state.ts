// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Add-application wizard's draft (WI-1082, extended in WI-1088): the two steps'
// fields as the operator leaves them, who set each value, and the two halves of the one
// checkout read. Pure — the component runs the port and carries the generations; this
// module only decides what a late answer may touch. The rules the tests hold:
//
//  · A field the operator typed (`origin: 'operator'`) is never overwritten by facts
//    or by defaults. Every other field takes the read's fact — present as observed,
//    absent as blank — so a checkout's answers never survive as the next checkout's
//    defaults: switching the folder, the remote or the source kind, an answer with the
//    fact absent, and a read that could not run all clear what was observed, and keep
//    what was typed.
//  · The REMOTE branch carries the CLI wizard's standing defaults (revision `main`,
//    the repository root, the `apprafter` namespace, the URL's basename as the
//    suggested name) as `origin: 'default'` — prefilled, editable, and always said to
//    be defaults, never observed facts. Arriving on the LOCAL branch puts them away
//    (a checkout answers for itself); coming back restores them.
//  · The two halves of one read land TOGETHER and stay APART: Git facts fill the four
//    Git fields, manifest facts fill the namespace — a missing `cue` never erases a
//    Git branch, a `missing` manifest never erases an observed namespace unless the
//    manifest answered, and the manifest's verdicts (missing, no workload, unreadable,
//    no tool) are carried for the steps to say.
//  · A chosen deploy environment is re-validated against each fresh manifest answer
//    (WI-1162): an env choice the new read does not declare retires undecided, a
//    still-declared choice and a deliberate base stand, and nothing ever prefills the
//    environment on its own. The explicit choice is the picker's alone (`deployPick`):
//    an untouched blank and a deleted text are never a silent base deploy.
//  · Every mode change (source kind, checkout path, named remote, a new read) raises
//    the generation. An answer whose generation is not the draft's current one is
//    dropped whole: a slow read of a path the operator left, or of a branch the wizard
//    switched away from, lands nowhere — never on the fields, never on the read's
//    shown state.
//  · Steps, choices and text never call anything: transitions end in state, and the
//    transport values are built only at Review (`model.ts`'s `reviewArgsOf`).
import {
  type AppProject,
  type CheckoutFacts,
  type CheckoutRead,
  type CheckoutUnavailableWhy,
  type CoverageGate,
  type FieldDraft,
  type GitProbeChoice,
  type ManifestFacts,
  type ManifestRead,
  type SourceKind,
  suggestedNameOf,
} from './model';

/** The Git half's shown state, bound to the path it asked about. */
export type GitInspectState =
  | { readonly status: 'idle' }
  | { readonly status: 'running'; readonly path: string }
  | { readonly status: 'facts'; readonly path: string; readonly facts: CheckoutFacts }
  | {
      readonly status: 'unavailable';
      readonly path: string;
      readonly why: CheckoutUnavailableWhy;
      readonly detail: string | null;
    };

/** The manifest half's shown state, bound to the same ask's path. */
export type ManifestInspectState =
  | { readonly status: 'idle' }
  | { readonly status: 'running'; readonly path: string }
  | { readonly status: 'read'; readonly path: string; readonly read: ManifestRead };

export interface AddAppDraft {
  readonly step: 0 | 1;
  readonly sourceKind: SourceKind;
  readonly repoUrl: FieldDraft;
  readonly revision: FieldDraft;
  readonly sourcePath: FieldDraft;
  readonly logicalName: FieldDraft;
  readonly namespace: FieldDraft;
  readonly env: FieldDraft;
  /**
   * The EXPLICIT deploy choice (WI-1162): `undecided` until the operator picked a
   * declared environment or Base — an untouched blank AND a deleted text are never a
   * silent base deploy. A typed environment is `env`; the Base card is `base`.
   */
  readonly deployPick: 'undecided' | 'base' | 'env';
  /**
   * The effective AppProject: a preset name while `projectCustom` is false, the
   * custom typed name (as left in the field) while it is true. A plain string —
   * beyond the presets the name must be a Kubernetes identifier, judged at the
   * review (`model.ts`'s `reviewArgsOf`) and shown on the field itself.
   */
  readonly project: AppProject;
  /** Whether the AppProject picker's Custom card is the chosen one. */
  readonly projectCustom: boolean;
  readonly gate: CoverageGate;
  /** The Git reachability choice the review carries; the CLI's default is the probe. */
  readonly gitProbe: GitProbeChoice;
  /** The checkout directory the local branch reads, as typed. */
  readonly localPath: string;
  /** The named remote the local read asks about; empty is the native `origin` default. */
  readonly localRemote: string;
  /** The Git half of the one checkout read. */
  readonly git: GitInspectState;
  /** The manifest half of the same read — kept apart, never folded into the Git half. */
  readonly manifest: ManifestInspectState;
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
  | {
      /** The declared-environments picker's explicit choice: a key, or `null` (Base). */
      readonly type: 'deploy';
      readonly value: string | null;
    }
  | { readonly type: 'project'; readonly value: AppProject }
  | {
      /** The AppProject picker's Custom card: the typed name becomes the project. */
      readonly type: 'projectCustom';
    }
  | {
      /** The custom AppProject field's text, as typed: it IS the project, as left. */
      readonly type: 'projectText';
      readonly value: string;
    }
  | { readonly type: 'gate'; readonly value: CoverageGate }
  | { readonly type: 'gitProbe'; readonly value: GitProbeChoice }
  | { readonly type: 'localPath'; readonly value: string; readonly generation: number }
  | { readonly type: 'localRemote'; readonly value: string; readonly generation: number }
  | { readonly type: 'inspectStart'; readonly path: string; readonly generation: number }
  | {
      readonly type: 'inspectAnswer';
      readonly path: string;
      readonly generation: number;
      readonly git: CheckoutRead;
      readonly manifest: ManifestRead;
    }
  | {
      /** The whole ask died (a cancelled or crashed native read): neither half answered. */
      readonly type: 'inspectFailed';
      readonly path: string;
      readonly generation: number;
    };

const blank: FieldDraft = { text: '', origin: 'untouched' };
/** The CLI wizard's standing defaults, prefilled and editable — never observed facts. */
const defaultOf = (text: string): FieldDraft => ({ text, origin: 'default' });
const REMOTE_DEFAULT_REVISION = 'main';
const REMOTE_DEFAULT_NAMESPACE = 'apprafter';

/**
 * A fresh wizard: the remote branch with the CLI's defaults standing (editable, said
 * to be defaults), the probe on, nothing observed, nothing running.
 */
export function initialAddAppDraft(): AddAppDraft {
  return {
    step: 0,
    sourceKind: 'remote',
    repoUrl: blank,
    revision: defaultOf(REMOTE_DEFAULT_REVISION),
    sourcePath: defaultOf(''),
    logicalName: blank,
    namespace: defaultOf(REMOTE_DEFAULT_NAMESPACE),
    env: blank,
    deployPick: 'undecided',
    project: 'apps',
    projectCustom: false,
    gate: 'present',
    gitProbe: 'probe',
    localPath: '',
    localRemote: '',
    git: { status: 'idle' },
    manifest: { status: 'idle' },
    generation: 0,
  };
}

/**
 * What the non-operator fields carry per branch: the LOCAL branch answers from a
 * checkout, so it starts blank; the REMOTE branch carries the CLI's defaults again.
 * Typed fields stand through every reset.
 */
function resetForKind(state: AddAppDraft, kind: SourceKind): AddAppDraft {
  const set = (draft: FieldDraft, fallback: FieldDraft): FieldDraft =>
    draft.origin === 'operator' ? draft : fallback;
  return {
    ...state,
    repoUrl: set(state.repoUrl, blank),
    revision: set(state.revision, kind === 'remote' ? defaultOf(REMOTE_DEFAULT_REVISION) : blank),
    sourcePath: set(state.sourcePath, kind === 'remote' ? defaultOf('') : blank),
    logicalName: set(state.logicalName, blank),
    namespace: set(
      state.namespace,
      kind === 'remote' ? defaultOf(REMOTE_DEFAULT_NAMESPACE) : blank,
    ),
  };
}

/**
 * One accepted fact of either half: fields the operator typed stand; every other field
 * takes the fact — present as observed, absent as blank. Nothing observed of a
 * previous checkout survives as the next one's default.
 */
const take = (draft: FieldDraft, fact: string | null): FieldDraft =>
  draft.origin === 'operator' ? draft : fact === null ? blank : { text: fact, origin: 'observed' };

/** The Git half's prefill: the four fields a checkout's facts answer for. */
function applyGitFacts(state: AddAppDraft, facts: CheckoutFacts): AddAppDraft {
  return {
    ...state,
    repoUrl: take(state.repoUrl, facts.repoUrl),
    revision: take(state.revision, facts.revision),
    // The checkout's path in its repository IS the source directory's observed fact
    // (the core renders it relative to the work-tree root).
    sourcePath: take(state.sourcePath, facts.relativePath),
    logicalName: take(state.logicalName, facts.name),
  };
}

/** The manifest half's prefill: the namespace the workload declares, when it does. */
function applyManifestFacts(state: AddAppDraft, facts: ManifestFacts): AddAppDraft {
  const next = { ...state, namespace: take(state.namespace, facts.namespace) };
  // WI-1162: the explicit choice is re-validated against THIS read's declared keys. An
  // environment choice the fresh manifest does not declare is stale — it retires to an
  // undecided blank, so a reinspection or a changed checkout can never carry an old
  // `<name>-<env>` into a review unchecked (and never silently onto base: the review
  // starts only on an explicit choice again). A still-declared choice and a deliberate
  // base stand; an undecided blank stays undecided.
  const chosen = next.env.text.trim();
  if (next.deployPick === 'env' && chosen !== '' && !facts.environments.includes(chosen)) {
    return { ...next, env: blank, deployPick: 'undecided' };
  }
  return next;
}

/**
 * What the last read observed is dropped — on a folder, remote or source-kind change,
 * and on a half that answered with no facts or could not run: those values are facts
 * about a checkout this wizard no longer shows, never defaults for the next one.
 * Typed fields stand; untouched fields stay untouched.
 */
function forgetGitObserved(state: AddAppDraft): AddAppDraft {
  const drop = (draft: FieldDraft): FieldDraft => (draft.origin === 'observed' ? blank : draft);
  return {
    ...state,
    repoUrl: drop(state.repoUrl),
    revision: drop(state.revision),
    sourcePath: drop(state.sourcePath),
    logicalName: drop(state.logicalName),
  };
}

/** The namespace is the manifest half's observed field; only its own verdict retires it. */
function forgetNamespace(state: AddAppDraft): AddAppDraft {
  return state.namespace.origin === 'observed' ? { ...state, namespace: blank } : state;
}

/** Both observed halves retire together: the read they came from is over. */
function forgetObserved(state: AddAppDraft): AddAppDraft {
  return forgetNamespace(forgetGitObserved(state));
}

/** A read that retired (a folder, remote or kind change): both halves go away with it. */
function retired(state: AddAppDraft, generation: number): AddAppDraft {
  return {
    ...forgetObserved(state),
    generation,
    git: { status: 'idle' },
    manifest: { status: 'idle' },
  };
}

export function wizardReducer(state: AddAppDraft, action: AddAppAction): AddAppDraft {
  switch (action.type) {
    case 'go':
      return { ...state, step: action.step };
    case 'sourceKind':
      // A switch retires any in-flight read (its generation is over), puts both read
      // halves away, resets what the fields carry per branch, and drops what the old
      // branch had observed: those were facts about the checkout the operator just
      // left, not defaults for what they chose.
      return resetForKind(
        { ...retired(state, action.generation), sourceKind: action.value },
        action.value,
      );
    case 'text': {
      // A DELETED environment text is no choice at all — never a silent base deploy
      // (WI-1162): the field retires to undecided, and the review waits again. A typed
      // environment is the operator's explicit env choice, on any branch.
      if (action.field === 'env') {
        if (action.value.trim() === '') {
          return { ...state, env: blank, deployPick: 'undecided' };
        }
        return { ...state, env: { text: action.value, origin: 'operator' }, deployPick: 'env' };
      }
      // The typed URL suggests the logical name — the CLI's basename default — while
      // the field is still the wizard's to suggest, and only on the branch the URL
      // belongs to. Never over an operator's word; a cleared URL withdraws the name.
      const suggests =
        action.field === 'repoUrl' &&
        state.sourceKind === 'remote' &&
        state.logicalName.origin !== 'operator';
      const suggested: string | null = suggests ? suggestedNameOf(action.value) : null;
      return {
        ...state,
        [action.field]: { text: action.value, origin: 'operator' },
        ...(suggests ? { logicalName: suggested === null ? blank : defaultOf(suggested) } : {}),
      };
    }
    case 'deploy':
      // The declared-environments picker's own choice (WI-1162): a key is the explicit
      // env deploy, `null` is the DELIBERATE base — a touched empty field, distinct
      // from an untouched blank and from a deleted text, both of which stay undecided.
      return action.value === null
        ? { ...state, env: { text: '', origin: 'operator' }, deployPick: 'base' }
        : { ...state, env: { text: action.value, origin: 'operator' }, deployPick: 'env' };
    case 'project':
      // A preset card: the exact preset is the project, and the custom field goes away.
      return { ...state, project: action.value, projectCustom: false };
    case 'projectCustom':
      // The Custom card: a custom word of the operator's stands; arriving from a
      // preset (or fresh) starts the field BLANK — never a preset silently carried
      // into a typed name (an 'apps…' concatenation is nobody's project), and the
      // review waits for the name, exactly the explicit-choice rule the deploy uses.
      return {
        ...state,
        projectCustom: true,
        project: state.projectCustom ? state.project : '',
      };
    case 'projectText':
      // The custom name, as typed — it IS the project until a preset card replaces it.
      return { ...state, project: action.value, projectCustom: true };
    case 'gate':
      return { ...state, gate: action.value };
    case 'gitProbe':
      return { ...state, gitProbe: action.value };
    case 'localPath':
    case 'localRemote':
      // Every edit of the read's identity retires what is in flight for the old one,
      // puts the old read's halves away with it, and drops the old checkout's observed
      // values: what is shown belongs to a read that no longer is.
      return retired({ ...state, [action.type]: action.value }, action.generation);
    case 'inspectStart':
      return {
        ...state,
        generation: action.generation,
        git: { status: 'running', path: action.path },
        manifest: { status: 'running', path: action.path },
      };
    case 'inspectAnswer': {
      // A late answer of a retired generation lands nowhere at all.
      if (action.generation !== state.generation) return state;
      // The Git half lands first — its facts, or its honest unavailability, which
      // retires the Git fields it may have observed before it.
      let next: AddAppDraft =
        action.git.kind === 'facts'
          ? {
              ...applyGitFacts(state, action.git.facts),
              git: { status: 'facts', path: action.path, facts: action.git.facts },
            }
          : {
              ...forgetGitObserved(state),
              git: {
                status: 'unavailable',
                path: action.path,
                why: action.git.why,
                detail: action.git.detail ?? null,
              },
            };
      // …the manifest half beside it, never folded into the Git answer: its own
      // verdict stands whether Git answered or not, and a non-fact verdict retires
      // only the namespace it may have observed — never a Git branch.
      next =
        action.manifest.kind === 'facts'
          ? {
              ...applyManifestFacts(next, action.manifest.facts),
              manifest: { status: 'read', path: action.path, read: action.manifest },
            }
          : {
              ...forgetNamespace(next),
              manifest: { status: 'read', path: action.path, read: action.manifest },
            };
      return next;
    }
    case 'inspectFailed':
      if (action.generation !== state.generation) return state;
      // The whole ask died before either half answered: the Git half says why the
      // wizard could not read, the manifest half goes back to never asked, and
      // nothing observed stands — the wizard asks for hand entry instead.
      return {
        ...forgetObserved(state),
        git: {
          status: 'unavailable',
          path: action.path,
          why: 'unrunnable',
          detail: null,
        },
        manifest: { status: 'idle' },
      };
  }
}
