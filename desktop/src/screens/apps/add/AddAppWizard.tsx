// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Add-application wizard's frame (WI-1082, wired in WI-1088): Source → Registration
// over the desktop's Wizard, ending in a Review press that asks `onReview` with exactly
// the editable arguments (`model.ts`'s `AddAppReviewArgs`, Git reachability choice
// included). The target is explicit — the owner names it; the wizard shows it and binds
// nothing. Nothing here writes or registers: no IPC runs in these steps, Review shows no
// success of its own — the owner mounts the real review/execute path (WI-1075) and
// closes this wizard when it chooses.
//
// WI-1162: when the local read declared environments, the frame holds the review until
// the deploy is an explicit choice — a declared key, or Base; an untouched blank never
// silently becomes a base registration, and the steps show the exact derived name.
//
// The one capability the wizard takes from its owner is the checkout port
// (`SourceInspect`): the local branch's read, run outside the frame's state. Every ask
// is OWNED while it is current: a folder or remote edit, a source switch, a newer ask
// and the mount going away all CANCEL the live ask through the port (`read_cancel`
// with the owner's id, in the real adapter), and every mode change raises a generation
// (`state.ts`), so an answer that arrives after — the cancelled native read's
// rejection included — lands nowhere. A read never blocks the form, and the form's
// text is never transport state — the review's arguments are built at the press, once.
// The optional `onGenerate` is the owner's actual native generator entry: the wizard
// exposes it only on a genuinely `missing` manifest verdict and invents no fallback of
// its own. With the folder it hands a ONE-USE reinspection callback bound to that exact
// selection, so a confirmed write (the generator's own verdict) can ask the form's one
// port for a fresh read of the same folder and remote — through the existing inspect
// path, under the same generations; a retired selection, a gone mount or a frame held
// still re-reads nothing (WI-1092). Nothing here writes or registers by itself.
import { useEffect, useReducer, useRef } from 'react';
import { Wizard } from '../../../components/Wizard';
import type { AddHints } from '../../../ipc/generated/AddHints';
import {
  type AddAppReviewArgs,
  type GenerateEntry,
  repoUrlProblem,
  reviewArgsOf,
  revisionProblem,
  type SourceInspect,
  type SourceInspectAsk,
  type SourceKind,
} from './model';
import { RegistrationStep } from './RegistrationStep';
import { SourceStep } from './SourceStep';
import { type DraftField, initialAddAppDraft, wizardReducer } from './state';

export const STEPS = ['Source', 'Registration'] as const;

export interface AddAppWizardProps {
  /** The target the registration will land on: explicit, named by the owner. */
  readonly target: string;
  /** The owner's checkout read (the real client's, or a test's); the wizard's only capability. */
  readonly inspect: SourceInspect;
  /**
   * The owner's actual native generator entry, when one exists: asked with THIS wizard's
   * exact currently selected folder and the ONE-USE reinspection callback bound to that
   * selection (a confirmed write asks the form's existing port for one fresh read of the
   * same folder and remote) — and offered ONLY on a genuinely `missing` manifest verdict
   * — never on an unreadable manifest, a failed read or a present package. Absent, the
   * wizard shows no Generate at all.
   */
  readonly onGenerate?: GenerateEntry | undefined;
  /** Asked on each Review press with exactly the editable arguments; never by anything else. */
  readonly onReview: (args: AddAppReviewArgs) => void;
  /**
   * The owner's work between the Review press and its answer (the fresh local re-read, the
   * prepare read): the frame holds still while it runs — Back, Close and a second Review
   * wait — without the frame knowing what the work is. Absent, the frame is never busy.
   */
  readonly busy?: boolean;
  /**
   * The route's best-effort target hints (WI-1163), handed through as plain facts —
   * the namespace suggestions beside the free field, the PlatformStack's default
   * environment as a suggestion only. `null` is "no answer yet" or "no answer
   * possible"; both show the same thing: nothing, and the form edits as before.
   * The hints never write the draft and never gate the review.
   */
  readonly hints?: AddHints | null | undefined;
  readonly onClose: () => void;
}

export function AddAppWizard({
  target,
  inspect,
  onGenerate,
  onReview,
  busy = false,
  hints = null,
  onClose,
}: AddAppWizardProps) {
  const [draft, dispatch] = useReducer(wizardReducer, undefined, initialAddAppDraft);
  // The generations: every mode change (kind, path, remote, a new read) raises it, and
  // an answer of another generation is dropped whole (`state.ts`).
  const generation = useRef(0);
  // The ask that is current: exactly one. Retiring it cancels the owned native read —
  // the owner's id goes back through the port — and its late answer, if any, is
  // dropped by the generation that retirement raised.
  const ask = useRef<SourceInspectAsk | null>(null);
  const retireAsk = () => {
    const live = ask.current;
    ask.current = null;
    if (live !== null) live.cancel();
  };
  // Answers land only while this mount is the live one. StrictMode runs a mount's effect
  // setup and cleanup twice, so the setup re-arms: the second lifetime must keep
  // dispatching, and only the truly gone mount must let its in-flight answer die — and
  // its owned native read be cancelled with it.
  const alive = useRef(false);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
      const live = ask.current;
      ask.current = null;
      if (live !== null) live.cancel();
    };
  }, []);
  // The frame-held-still mirror (`busy`): while the owner's review work runs, nothing —
  // a late generate result included — starts a read behind the review's back. The effect
  // keeps the mirror true to the latest prop the one-use callback below can see.
  const busyRef = useRef(busy);
  useEffect(() => {
    busyRef.current = busy;
  }, [busy]);

  /** Ask the port once; the answer's generation decides whether it lands. */
  const runInspect = (path: string) => {
    const asked = path.trim();
    if (asked === '') return;
    const remoteText = draft.localRemote.trim();
    const remote = remoteText === '' ? null : remoteText;
    retireAsk();
    const gen = ++generation.current;
    dispatch({ type: 'inspectStart', path: asked, generation: gen });
    const live = inspect(asked, remote);
    ask.current = live;
    void live.answer.then(
      (read) => {
        if (!alive.current) return;
        dispatch({
          type: 'inspectAnswer',
          path: asked,
          generation: gen,
          git: read.git,
          manifest: read.manifest,
        });
      },
      // A cancelled or crashed ask ends the whole read in the wizard's words — never
      // a stuck spinner, never the raw error. A cancelled read's answer is dropped
      // anyway: retirement raised the generation before the rejection arrived.
      () => {
        if (!alive.current) return;
        dispatch({ type: 'inspectFailed', path: asked, generation: gen });
      },
    );
  };

  /**
   * The ONE-USE reinspection callback a Generate press hands its owner: a confirmed
   * write (the generator's own verdict — a partial result included) may call it once to
   * ask this form's existing port for one fresh read of the exact folder and remote the
   * live read answered for. The call is bound to the selection of its press — the
   * generation is captured here and checked at the call — so a retired selection (the
   * folder or the named remote edited, A→B→A included, a source switch, a newer read),
   * a mount that went away, or a frame held still makes the one call land nowhere: no
   * re-read, no stale facts, and only ever this one call that could ask. The read goes
   * through `runInspect` — the same owned ask path as every other read, its answer
   * landing under the generations it raises; nothing advances, nothing registers.
   */
  const makeReinspect = (folder: string): (() => void) => {
    const armedAt = generation.current;
    let spent = false;
    return () => {
      if (spent) return;
      spent = true;
      if (!alive.current || busyRef.current || generation.current !== armedAt) return;
      runInspect(folder);
    };
  };

  const onKind = (kind: SourceKind) => {
    retireAsk();
    dispatch({ type: 'sourceKind', value: kind, generation: ++generation.current });
    // Arriving on the local branch with a path already entered reads it at once.
    if (kind === 'local' && draft.localPath.trim() !== '') runInspect(draft.localPath);
  };

  // Leaving either local-identity field (the folder or the named remote) asks the
  // port — once, and only for a read not yet answered: a read that already answered
  // (or said why it could not) is not re-asked by a mere blur; Try again is the
  // re-ask. Tab here is the keyboard path to the read, as is Enter below.
  const onLeaveLocalPath = () => {
    if (
      draft.sourceKind === 'local' &&
      draft.localPath.trim() !== '' &&
      draft.git.status === 'idle'
    ) {
      runInspect(draft.localPath);
    }
  };

  const onText = (field: DraftField, value: string) => {
    dispatch({ type: 'text', field, value });
  };

  const sourceReady =
    repoUrlProblem(draft.repoUrl.text.trim()) === null &&
    revisionProblem(draft.revision.text.trim()) === null;
  const args = reviewArgsOf(draft);
  // A folder the operator chose but whose read has not answered holds the step: an
  // explicit folder is read before its fields can pass as settled. Never started, Enter
  // and Continue START that read (keyboard access to inspecting) instead of bypassing
  // it; while the read runs they wait; when it answered — facts, or an explicit
  // unavailable with the hand-entry fallback — the step goes on. An empty folder field
  // asks for no read at all.
  const folder = draft.localPath.trim();
  const unreadFolder = draft.sourceKind === 'local' && folder !== '' && draft.git.status === 'idle';
  const readingFolder =
    draft.sourceKind === 'local' && folder !== '' && draft.git.status === 'running';
  // The manifest half's verdict decides how a local folder may go on, exactly as the
  // CLI's own step does. MISSING and NO-WORKLOAD refuse the local registration: the
  // folder has no manifest until it is generated (the owner's callback, on Missing
  // only), or it is a package that is not an AppRafter workload at all — never an
  // apparently valid local registration. The ways out are the real ones: Generate
  // (exact folder), another folder, or the deliberate switch to the Git URL mode.
  // A tool or parse UNAVAILABILITY is the CLI's manual path: going on is allowed, but
  // the step says plainly what is unknown — what the folder declares was not checked.
  const manifestRead = draft.manifest.status === 'read' ? draft.manifest.read : null;
  const localRefused =
    draft.sourceKind === 'local' &&
    (manifestRead?.kind === 'missing' || manifestRead?.kind === 'no-workload');
  const manifestUnchecked =
    draft.sourceKind === 'local' &&
    (manifestRead?.kind === 'unavailable' || manifestRead?.kind === 'unreadable');
  // WI-1162: once the local read declared environments, an undecided blank is never a
  // silent base deploy — the review waits for an explicit choice (a declared key, or
  // Base; a typed environment counts too). A DELETED text retires to undecided as well.
  // `reviewArgsOf` still folds the chosen blank to `null` (the transport's base deploy);
  // the GATE is the UI's, here, where the declared facts are known.
  const declaredEnvs =
    draft.sourceKind === 'local' && manifestRead?.kind === 'facts'
      ? manifestRead.facts.environments
      : [];
  const envChoiceMissing = declaredEnvs.length > 0 && draft.deployPick === 'undecided';

  const next =
    draft.step === 0
      ? {
          label: 'Continue',
          disabled: !sourceReady || readingFolder || localRefused,
          hint: unreadFolder
            ? 'The chosen folder is read first: leave the field or press Enter.'
            : localRefused && manifestRead?.kind === 'missing'
              ? 'No manifest here: generate it, choose another folder, or register from a Git URL.'
              : localRefused
                ? 'The manifest was checked: it declares no AppRafter workload — not a local registration; register from a Git URL.'
                : manifestUnchecked
                  ? `The manifest could not be checked: what the folder declares is unknown; registering without manifest facts on ${target}.`
                  : `Registers on target ${target}.`,
          go: () => {
            if (unreadFolder) runInspect(folder);
            else dispatch({ type: 'go', step: 1 });
          },
        }
      : {
          label: 'Review',
          disabled: args === null || envChoiceMissing,
          hint:
            args === null
              ? 'Name, namespace and AppProject: what Kubernetes could have.'
              : envChoiceMissing
                ? 'Pick the deploy environment — or Base — before the review: the manifest declares environments, so a blank field is never a silent base deploy.'
                : `Registers on target ${target}; nothing writes before the review runs.`,
          go: () => {
            if (args !== null && !envChoiceMissing) onReview(args);
          },
        };

  return (
    <Wizard
      title={`Add application to ${target}`}
      steps={[...STEPS]}
      step={draft.step}
      hint={next.hint}
      onBack={() => dispatch({ type: 'go', step: 0 })}
      nextLabel={next.label}
      nextDisabled={next.disabled}
      busy={busy}
      onNext={next.go}
      onClose={onClose}
    >
      {draft.step === 0 ? (
        <SourceStep
          draft={draft}
          onKind={onKind}
          onText={onText}
          onLocalPath={(value) => {
            retireAsk();
            dispatch({ type: 'localPath', value, generation: ++generation.current });
          }}
          onLocalRemote={(value) => {
            retireAsk();
            dispatch({ type: 'localRemote', value, generation: ++generation.current });
          }}
          onLeaveLocalPath={onLeaveLocalPath}
          onRetryInspect={() => runInspect(draft.localPath)}
          onProbe={(value) => dispatch({ type: 'gitProbe', value })}
          // The folder rides with the ask, and so does the ONE-USE reinspection callback
          // minted at THIS press: the owner receives THIS wizard's exact selection and a
          // callback bound to it — never an unbound action.
          onGenerate={
            onGenerate === undefined ? undefined : (path) => onGenerate(path, makeReinspect(path))
          }
        />
      ) : (
        <RegistrationStep
          target={target}
          hints={hints}
          draft={draft}
          onText={onText}
          onDeploy={(value) => dispatch({ type: 'deploy', value })}
          onProject={(value) => dispatch({ type: 'project', value })}
          onProjectCustom={() => dispatch({ type: 'projectCustom' })}
          onProjectText={(value) => dispatch({ type: 'projectText', value })}
          onGate={(value) => dispatch({ type: 'gate', value })}
        />
      )}
    </Wizard>
  );
}
