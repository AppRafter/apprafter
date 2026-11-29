// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Add-application wizard's Source step (WI-1082): where the registration's facts
// come from. The remote branch is the primary path — an explicit repository URL, the
// revision (branch, tag or SHA) and the in-repo source directory, all typed by hand. The
// local branch adds a checkout directory on this machine: when its path is left, the
// wizard asks the owner's inspection port (WI-1081's client, adapted) for the checkout's
// git facts, and the untouched fields prefill from what actually came back — each such
// value said to be from the checkout, a hand-typed value never overwritten.
//
// Nothing here reads anything itself: no opener, no filesystem, no directory picker, no
// credential, no recent projects, no validation badge — the port is the one capability,
// and it belongs to the owner. A read that found no facts (`no-git`, `unrunnable`) says
// so and asks for hand entry; it never invites a scaffold — a missing workload or a
// failed read is not a generation offer (the local generation action, when it exists, is
// its own wired flow, not this step's fallback).
import { Button } from '../../../components/Button';
import { ChoiceCardGroup } from '../../../components/ChoiceCardGroup';
import { TextField } from '../../../components/TextField';
import {
  type CheckoutUnavailableWhy,
  repoUrlProblem,
  revisionProblem,
  SOURCE_KINDS,
  type SourceKind,
} from './model';
import type { AddAppDraft, DraftField } from './state';

export interface SourceStepProps {
  readonly draft: AddAppDraft;
  readonly onKind: (kind: SourceKind) => void;
  /** One text field's edit: the value becomes this field's, set by hand. */
  readonly onText: (field: DraftField, value: string) => void;
  /** The checkout directory's edit (the local branch's path). */
  readonly onLocalPath: (value: string) => void;
  /** The checkout field was left: the moment a read may ask the port. */
  readonly onLeaveLocalPath: () => void;
  /** Try again, after a read that could not run. */
  readonly onRetryInspect: () => void;
}

const KIND_CARDS: ReadonlyArray<{
  readonly value: SourceKind;
  readonly label: string;
  readonly sub: string;
}> = [
  {
    value: 'remote',
    label: 'Remote repository',
    sub: 'A URL Argo CD clones',
  },
  {
    value: 'local',
    label: 'Local checkout',
    sub: 'Read the facts from a directory here',
  },
];

/** Why no facts could be read at all, in the wizard's words. */
function unavailableLine(why: CheckoutUnavailableWhy, detail: string | null): string {
  if (why === 'no-git')
    return 'git is not available on this machine, so the checkout was not read.';
  return `The checkout could not be read${detail === null ? '.' : `: ${detail}`}`;
}

/** A field's hint: what it wants, or — for an observed value — where it came from. */
function hintOf(
  draft: AddAppDraft,
  field: 'repoUrl' | 'revision' | 'sourcePath',
  problem: string | null,
): string {
  if (draft[field].origin === 'observed') {
    return problem ?? 'From the checkout (git).';
  }
  switch (field) {
    case 'repoUrl':
      return problem ?? 'The repository Argo CD clones.';
    case 'revision':
      return problem ?? 'The branch, tag or SHA the registration tracks.';
    case 'sourcePath':
      return problem ?? 'The directory in the repository; empty is the repository root.';
  }
}

export function SourceStep({
  draft,
  onKind,
  onText,
  onLocalPath,
  onLeaveLocalPath,
  onRetryInspect,
}: SourceStepProps) {
  const local = draft.sourceKind === 'local';
  const urlProblem = repoUrlProblem(draft.repoUrl.text.trim());
  const revisionIssue = revisionProblem(draft.revision.text.trim());
  const read = draft.inspection;
  return (
    <>
      <ChoiceCardGroup
        legend="Source"
        value={draft.sourceKind}
        options={SOURCE_KINDS.map(
          (value) => KIND_CARDS.find((card) => card.value === value) ?? { value, label: value },
        )}
        onChange={onKind}
      />
      <TextField
        label="Repository URL"
        value={draft.repoUrl.text}
        placeholder="https://git.example.com/acme/app.git"
        aria-invalid={urlProblem !== null && draft.repoUrl.text !== '' ? true : undefined}
        hint={hintOf(draft, 'repoUrl', urlProblem === null ? null : 'Enter the repository URL.')}
        onChange={(value) => onText('repoUrl', value)}
      />
      <TextField
        label="Revision"
        value={draft.revision.text}
        placeholder="branch, tag or SHA"
        aria-invalid={revisionIssue !== null && draft.revision.text !== '' ? true : undefined}
        hint={hintOf(draft, 'revision', revisionIssue === null ? null : 'Enter a revision.')}
        onChange={(value) => onText('revision', value)}
      />
      <TextField
        label="Source directory"
        value={draft.sourcePath.text}
        placeholder="/"
        hint={hintOf(draft, 'sourcePath', null)}
        onChange={(value) => onText('sourcePath', value)}
      />
      {local && (
        <>
          <TextField
            label="Checkout directory"
            value={draft.localPath}
            placeholder="/home/me/src/acme/app"
            hint="An absolute path on this machine. Read when you leave the field, or on Enter."
            onChange={onLocalPath}
            onBlur={onLeaveLocalPath}
          />
          {read.status === 'running' && (
            <p className="wizard-notice" role="status">
              {`Reading ${read.path}…`}
            </p>
          )}
          {read.status === 'facts' && (
            <p className="wizard-notice" role="status">
              {read.facts.detachedHead
                ? `${read.path}: HEAD is detached, so no revision was observed; enter it by hand.`
                : `${read.path}: the checkout's facts filled the fields they had.`}
            </p>
          )}
          {read.status === 'unavailable' && (
            <p className="wizard-notice" role="note">
              {unavailableLine(read.why, read.detail)} Enter the source fields by hand.
              <br />
              <Button size={26} variant="ghost" onClick={onRetryInspect}>
                Try again
              </Button>
            </p>
          )}
        </>
      )}
    </>
  );
}
