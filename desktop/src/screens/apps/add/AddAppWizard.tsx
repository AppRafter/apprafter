// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Add-application wizard's frame (WI-1082): Source → Registration over the desktop's
// Wizard, ending in a Review press that asks `onReview` with exactly the editable
// arguments (`model.ts`'s `AddAppReviewArgs`). The target is explicit — the owner names
// it; the wizard shows it and binds nothing. Nothing here writes or registers: no IPC
// runs in these steps, Review shows no success of its own — the owner mounts the real
// review/execute path (WI-1075) and closes this wizard when it chooses.
//
// The one capability the wizard takes from its owner is the checkout port (`SourceInspect`):
// the local branch's read, run outside the frame's state. Every mode change raises a
// generation (`state.ts`), so an answer that arrives after the operator edited the path or
// switched the source kind lands nowhere; a read never blocks the form, and the form's
// text is never transport state — the review's arguments are built at the press, once.
import { useEffect, useReducer, useRef } from 'react';
import { Wizard } from '../../../components/Wizard';
import {
  type AddAppReviewArgs,
  repoUrlProblem,
  reviewArgsOf,
  revisionProblem,
  type SourceInspect,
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
  /** Asked on each Review press with exactly the editable arguments; never by anything else. */
  readonly onReview: (args: AddAppReviewArgs) => void;
  readonly onClose: () => void;
}

export function AddAppWizard({ target, inspect, onReview, onClose }: AddAppWizardProps) {
  const [draft, dispatch] = useReducer(wizardReducer, undefined, initialAddAppDraft);
  // The generations: every mode change (kind, path, a new read) raises it, and an answer
  // of another generation is dropped whole (`state.ts`).
  const generation = useRef(0);
  // Answers land only while this mount is the live one. StrictMode runs a mount's effect
  // setup and cleanup twice, so the setup re-arms: the second lifetime must keep
  // dispatching, and only the truly gone mount must let its in-flight answer die.
  const alive = useRef(false);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);

  /** Ask the port once; the answer's generation decides whether it lands. */
  const runInspect = (path: string) => {
    const asked = path.trim();
    if (asked === '') return;
    const gen = ++generation.current;
    dispatch({ type: 'inspectStart', path: asked, generation: gen });
    void inspect(asked).then(
      (read) => {
        if (!alive.current) return;
        if (read.kind === 'facts') {
          dispatch({ type: 'inspectFacts', path: asked, generation: gen, facts: read.facts });
        } else {
          dispatch({
            type: 'inspectUnavailable',
            path: asked,
            generation: gen,
            why: read.why,
            detail: read.detail ?? null,
          });
        }
      },
      // A port that rejects (a crashed client, a cancelled adapter) ends the read as
      // unavailable, in the wizard's words — never a stuck spinner, never the raw error.
      () => {
        if (!alive.current) return;
        dispatch({
          type: 'inspectUnavailable',
          path: asked,
          generation: gen,
          why: 'unrunnable',
          detail: null,
        });
      },
    );
  };

  const onKind = (kind: SourceKind) => {
    dispatch({ type: 'sourceKind', value: kind, generation: ++generation.current });
    // Arriving on the local branch with a path already entered reads it at once.
    if (kind === 'local' && draft.localPath.trim() !== '') runInspect(draft.localPath);
  };

  // Leaving the field asks the port — once, and only for a folder not yet read: a read
  // that already answered (or said why it could not) is not re-asked by a mere blur; Try
  // again is the re-ask. Tab here is the keyboard path to the read, as is Enter below.
  const onLeaveLocalPath = () => {
    if (
      draft.sourceKind === 'local' &&
      draft.localPath.trim() !== '' &&
      draft.inspection.status === 'idle'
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
  const unreadFolder =
    draft.sourceKind === 'local' && folder !== '' && draft.inspection.status === 'idle';
  const readingFolder =
    draft.sourceKind === 'local' && folder !== '' && draft.inspection.status === 'running';

  const next =
    draft.step === 0
      ? {
          label: 'Continue',
          disabled: !sourceReady || readingFolder,
          hint: unreadFolder
            ? 'The chosen folder is read first: leave the field or press Enter.'
            : `Registers on target ${target}.`,
          go: () => {
            if (unreadFolder) runInspect(folder);
            else dispatch({ type: 'go', step: 1 });
          },
        }
      : {
          label: 'Review',
          disabled: args === null,
          hint:
            args === null
              ? 'Name and namespace: lowercase letters, digits and dashes.'
              : `Registers on target ${target}; nothing writes before the review runs.`,
          go: () => {
            if (args !== null) onReview(args);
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
      onNext={next.go}
      onClose={onClose}
    >
      {draft.step === 0 ? (
        <SourceStep
          draft={draft}
          onKind={onKind}
          onText={onText}
          onLocalPath={(value) =>
            dispatch({ type: 'localPath', value, generation: ++generation.current })
          }
          onLeaveLocalPath={onLeaveLocalPath}
          onRetryInspect={() => runInspect(draft.localPath)}
        />
      ) : (
        <RegistrationStep
          draft={draft}
          onText={onText}
          onProject={(value) => dispatch({ type: 'project', value })}
          onGate={(value) => dispatch({ type: 'gate', value })}
        />
      )}
    </Wizard>
  );
}
