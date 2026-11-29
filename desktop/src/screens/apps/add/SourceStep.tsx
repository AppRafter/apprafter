// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Add-application wizard's Source step (WI-1082, showing real facts in WI-1088):
// where the registration's facts come from. The remote branch is the primary path — an
// explicit repository URL, the revision and the in-repo source directory, prefilled
// with the CLI wizard's standing defaults (main, the repository root, the apprafter
// namespace, the URL's suggested name), each clearly said to be a default and never an
// observed fact. The local branch adds a checkout directory on this machine: when its
// path is left, the wizard asks the owner's inspection port — the real client (WI-1081)
// adapted in `adapter.ts` — and the two halves answer TOGETHER but stand APART: the
// Git facts beside the manifest's verdict, the detected namespace and declared
// environments, no-workload, missing, unreadable and no tool each said for itself.
// Untouched fields prefill from what actually came back, each such value said to be
// from the checkout or the manifest; a hand-typed value is never overwritten.
//
// Nothing here reads anything itself: no opener, no filesystem, no directory picker,
// no credential, no recent projects, no validation badge — the port is the one
// capability, and it belongs to the owner. A read that found no Git facts (`no-git`,
// `unrunnable`) says so and asks for hand entry. A genuinely `missing` manifest is the
// ONE verdict that may invite a scaffold, and only through the owner's actual
// `onGenerate` callback — with no callback supplied, no Generate is shown, and no
// failed or unreadable read ever offers one. Nothing here says "validated": a
// namespace read is a picker fact, not an app validation.
import { Button } from '../../../components/Button';
import { ChoiceCardGroup } from '../../../components/ChoiceCardGroup';
import { TextField } from '../../../components/TextField';
import {
  type CheckoutUnavailableWhy,
  GIT_PROBES,
  type GitProbeChoice,
  type ManifestRead,
  type ManifestUnavailableWhy,
  type ManifestUnreadableWhy,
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
  /** The named remote the local read asks about; empty is the native origin default. */
  readonly onLocalRemote: (value: string) => void;
  /** The checkout field was left: the moment a read may ask the port. */
  readonly onLeaveLocalPath: () => void;
  /** Try again, after a read that could not run. */
  readonly onRetryInspect: () => void;
  /** The Git reachability choice the review will carry. */
  readonly onProbe: (probe: GitProbeChoice) => void;
  /**
   * The owner's actual native generator, when one exists: asked with the exact folder
   * the live read answered for. Offered ONLY on a genuinely `missing` manifest
   * verdict. Absent, the step shows no Generate at all.
   */
  readonly onGenerate?: ((path: string) => void) | undefined;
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

const PROBE_CARDS: ReadonlyArray<{
  readonly value: GitProbeChoice;
  readonly label: string;
  readonly sub: string;
}> = [
  {
    value: 'probe',
    label: 'Check the remote',
    sub: 'The CLI’s default: git ls-remote must answer before anything writes.',
  },
  {
    value: 'skip',
    label: 'Skip the check',
    sub: 'Register without contacting the repository.',
  },
];

const PROBE_DETAIL: Record<GitProbeChoice, string> = {
  probe: 'The native registration runs the reachability probe first (the CLI’s default).',
  skip: 'The native registration skips the probe; the first contact is the clone itself.',
};

/** Why no Git facts could be read at all, in the wizard's words. */
function unavailableLine(why: CheckoutUnavailableWhy, detail: string | null): string {
  if (why === 'no-git')
    return 'git is not available on this machine, so the checkout was not read.';
  return `The checkout could not be read${detail === null ? '.' : `: ${detail}`}`;
}

/** A manifest half's verdict, in the wizard's words — never a 'validated' claim. */
function manifestLine(read: ManifestRead): string {
  switch (read.kind) {
    case 'facts': {
      const namespace =
        read.facts.namespace === null
          ? 'no namespace declared (the destination namespace applies)'
          : `namespace ${read.facts.namespace}`;
      const environments =
        read.facts.environments.length === 0
          ? 'no environments declared (base only)'
          : `environments: ${read.facts.environments.join(', ')}`;
      return `The manifest was read: ${namespace}; ${environments}.`;
    }
    case 'missing':
      return 'No manifest here: the folder holds no apprafter manifest to read.';
    case 'no-workload':
      return 'A manifest bundle is here, but it declares no AppRafter workload — nothing to prefill, and no scaffold over an existing package.';
    case 'unreadable': {
      const whys: Record<ManifestUnreadableWhy, string> = {
        'link-out-of-selection': 'a manifest entry links outside the selected folder.',
        'unreadable-input': 'a manifest input could not be read from disk.',
        'empty-bundle': 'the manifest bundle holds no CUE to evaluate.',
        'cue-unavailable': 'cue could not be run at all.',
        'cue-failed': 'cue ran and refused the manifest.',
        'cue-timed-out': 'the cue evaluation exceeded its bound and was stopped.',
      };
      return `The manifest could not be read: ${whys[read.why]}`;
    }
    case 'unavailable': {
      const whys: Record<ManifestUnavailableWhy, string> = {
        'no-cue': 'The manifest was not read: cue is not available on this machine.',
        'invalid-selection':
          'The manifest was not read: the selection is not a usable manifest folder.',
        'unreadable-folder': 'The manifest was not read: the selected folder could not be read.',
      };
      return whys[read.why];
    }
  }
}

/** A field's hint: what it wants, where a value came from, or the default it stands on. */
function hintOf(
  draft: AddAppDraft,
  field: 'repoUrl' | 'revision' | 'sourcePath',
  problem: string | null,
): string {
  if (draft[field].origin === 'observed') {
    return problem ?? 'From the checkout (git).';
  }
  if (draft[field].origin === 'default') {
    return problem ?? DEFAULT_HINTS[field];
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

/** What a prefilled default says about itself: a default, never an observed fact. */
const DEFAULT_HINTS: Record<'repoUrl' | 'revision' | 'sourcePath', string> = {
  repoUrl: '',
  revision: 'Default: the CLI’s main. A branch, tag or SHA.',
  sourcePath: 'Default: the repository root.',
};

export function SourceStep({
  draft,
  onKind,
  onText,
  onLocalPath,
  onLocalRemote,
  onLeaveLocalPath,
  onRetryInspect,
  onProbe,
  onGenerate,
}: SourceStepProps) {
  const local = draft.sourceKind === 'local';
  const urlProblem = repoUrlProblem(draft.repoUrl.text.trim());
  const revisionIssue = revisionProblem(draft.revision.text.trim());
  const git = draft.git;
  const manifest = draft.manifest;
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
          <TextField
            label="Git remote"
            value={draft.localRemote}
            placeholder="origin"
            hint="Which of the checkout’s remotes the read asks; empty is origin. Read when you leave the field."
            onChange={onLocalRemote}
            onBlur={onLeaveLocalPath}
          />
          {git.status === 'running' && (
            <p className="wizard-notice" role="status">
              {`Reading ${git.path}…`}
            </p>
          )}
          {git.status === 'facts' && (
            <p className="wizard-notice" role="status">
              {git.facts.detachedHead
                ? `${git.path}: HEAD is detached, so no revision was observed; enter it by hand.`
                : `${git.path}: the checkout’s Git facts filled the fields they had.`}
            </p>
          )}
          {git.status === 'unavailable' && (
            <p className="wizard-notice" role="note">
              {unavailableLine(git.why, git.detail)} Enter the source fields by hand.
              <br />
              <Button size={26} variant="ghost" onClick={onRetryInspect}>
                Try again
              </Button>
            </p>
          )}
          {/* The manifest half, said for itself — beside the Git half, never folded. */}
          {manifest.status === 'read' && (
            <p className="wizard-notice" role="status">
              {manifestLine(manifest.read)}
              {manifest.read.kind === 'missing' && onGenerate !== undefined && (
                <>
                  <br />
                  {/* The exact folder of the live read — never an unbound action. */}
                  <Button size={26} variant="ghost" onClick={() => onGenerate(manifest.path)}>
                    Generate the manifest
                  </Button>
                </>
              )}
            </p>
          )}
        </>
      )}
      <ChoiceCardGroup
        legend="Git reachability check"
        value={draft.gitProbe}
        columns={2}
        options={GIT_PROBES.map(
          (value) => PROBE_CARDS.find((card) => card.value === value) ?? { value, label: value },
        )}
        hint={PROBE_DETAIL[draft.gitProbe]}
        onChange={onProbe}
      />
    </>
  );
}
