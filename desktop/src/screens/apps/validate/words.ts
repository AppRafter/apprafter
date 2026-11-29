// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Validate panel's own words (WI-1132), pure and tested apart from the mount: every
// verdict arm of the typed door (generated/SelectedValidation) said for itself, in the
// wire's own facts and never a re-derivation. A `valid` answer is valid — including a
// roster of zero, which is a valid package and never dressed up as a missing manifest —
// and an `invalid` one carries the tool's exact findings beside it, unsoftened. The
// ends that are not verdicts at all — a missing cue, a selection that could not be
// read, a cancelled run, a refused read — each have their own headline, so "the tool is
// missing" never reads as "the manifest is invalid".
import type { UnreadableWhy } from '../../../ipc/generated/UnreadableWhy';
import type { ValidationScope } from '../../../ipc/generated/ValidationScope';
import type { ValidationScopeKind } from '../../../ipc/generated/ValidationScopeKind';

/** Which selected source shape the verdict is about, as the scope kind names it. */
export const SCOPE_KIND_WORDS: Record<ValidationScopeKind, string> = {
  project_package: 'the project’s apprafter package',
  package_folder: 'the package folder’s own CUE',
  single_file: 'the single selected file',
};

/**
 * The exact files/scope the read evaluated — the scope's OWN returned file names, in the
 * order the answer carried them, never a listing of our own.
 */
export const scopeLine = (scope: ValidationScope): string => {
  const count = scope.files.length;
  const names = scope.files.join(', ');
  const kind = SCOPE_KIND_WORDS[scope.kind];
  return count === 0
    ? `Evaluated no files — ${kind}.`
    : `Evaluated ${count} ${count === 1 ? 'file' : 'files'} — ${kind}: ${names}.`;
};

/** The valid verdict's headline: a real count, and the honest zero said as valid. */
export const validHeadline = (workloads: number): string =>
  workloads === 0
    ? 'Valid — the bundle declares no workloads'
    : `Valid — ${workloads} ${workloads === 1 ? 'workload' : 'workloads'}`;

/** Why a valid package with zero workloads is still valid, never a missing manifest. */
export const EMPTY_ROSTER_LINE =
  'A package with zero workloads is valid: this selection has no AppRafter workload to deploy, and nothing is missing from it.';

/** Why a present manifest could not be evaluated, one arm at a time. */
export const UNREADABLE_LINES: Record<UnreadableWhy, string> = {
  link_out_of_selection:
    'A manifest entry links outside the selected folder, so the selection was not evaluated.',
  unreadable_input:
    'A manifest input could not be read from disk, so the selection was not evaluated.',
  empty_bundle: 'The manifest bundle holds no CUE to evaluate.',
  cue_unavailable: 'cue is not available on this machine, so the selection was not evaluated.',
  cue_failed: 'cue ran but failed before it could answer, so the selection was not evaluated.',
  cue_timed_out: 'The cue evaluation exceeded its bound and was stopped.',
};

/** The unreadable verdict's headline; the missing tool is its own distinct outcome. */
export const MISSING_CUE_HEADLINE = 'cue is missing';

/** The unreadable verdict's headline; the missing tool is its own distinct outcome. */
export const unreadableHeadline = (why: UnreadableWhy): string =>
  why === 'cue_unavailable' ? MISSING_CUE_HEADLINE : 'The selection could not be evaluated';

/** A missing manifest at an explicitly chosen path, said as its own fact. */
export const missingLine = (path: string): string =>
  `No CUE manifest was found at ${path}, so there was nothing to evaluate.`;

/**
 * A cancelled run, distinct from every verdict: the read stops before it could answer —
 * the cue child may already have been evaluating, so nothing is claimed about how far it
 * got — and no project file was touched (the door writes only its own scratch, whatever
 * the moment).
 */
export const cancelledLine = (path: string): string =>
  `The validation of ${path} was stopped before it could answer: there is no validation verdict. Your project files were not changed.`;

/** A workloads roster row's one fact, as the wire words an undeclared one: never invented. */
export const rosterFact = (fact: string): string => (fact === '' ? '(not declared)' : fact);

/** The declared environment keys, or the repo's word for a base-only workload. */
export const environmentsCell = (environments: readonly string[]): string =>
  environments.length === 0 ? '(base)' : environments.join(', ');
