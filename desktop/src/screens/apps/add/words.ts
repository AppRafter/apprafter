// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Add-application mount's typed verdicts, in words (WI-1086): every prepared/execute
// answer the wire can carry — the form gate's refusals, the registration prepare's typed
// ends (generated/AppAddPrepared), and the confirmed execute's `RegistrationApplied` —
// gets its own honest sentence, and nothing is ever dressed up as a success that is not
// one. `created` is the ONE success; `already_exists` (the apiserver's verdict), `unknown`
// (no definitive verdict — nothing retries) and `refused` (the typed pre-commit why) say
// so. The advisory present-mode notice rides the created toast without ever becoming a
// coverage claim: it says only that no matching credential was found.
//
// Pure words: no IPC, no React, no state. The flow (AddAppFlow.tsx) decides where a
// sentence shows; this module decides what it says.
import type { AppAddFormRefusal } from '../../../ipc/generated/AppAddFormRefusal';
import type { AppAddPrepared } from '../../../ipc/generated/AppAddPrepared';
import type { NoRegistration } from '../../../ipc/generated/NoRegistration';
import type { ProbeUnavailable } from '../../../ipc/generated/ProbeUnavailable';
import type { RegistrationApplied } from '../../../ipc/generated/RegistrationApplied';
import type { JsonValue } from '../../../ipc/generated/serde_json/JsonValue';
import type { UiError } from '../../../ipc/generated/UiError';
import type { AppProject } from './model';

/** A codeless message, as the ErrorPanel and the failure keeper show one. */
export const plainError = (message: string): UiError => ({
  code: null,
  message,
  help: null,
  causes: [],
  fields: {},
});

/** Which form field the native gate names, in words. */
const FIELD_LABELS: Record<string, string> = {
  repository: 'repository URL',
  revision: 'revision',
  directory: 'source directory',
  name: 'application name',
  project: 'AppProject',
  namespace: 'destination namespace',
  environment: 'environment',
};

const fieldLabel = (field: string): string => FIELD_LABELS[field] ?? field;

/** The form gate's refusal, before anything was read or probed: which field, and why. */
export function formRefusalLine(why: AppAddFormRefusal): string {
  switch (why.why) {
    case 'empty':
      return `The ${fieldLabel(why.field)} is empty.`;
    case 'option_shaped':
      return `The ${fieldLabel(why.field)} cannot begin with a dash.`;
    case 'unsafe_remote':
      return `The repository ${why.repo} was refused: it carries embedded credentials or a query. Remove them and try again.`;
    case 'ambiguous_remote':
      return 'The repository was refused: this remote form is ambiguous, so the registration shape cannot be derived from it.';
    case 'unsupported_remote':
      return 'The repository was refused: this remote scheme is not supported.';
    case 'manifest_file':
      return `The source directory ${why.path} is a manifest file, not a directory.`;
    case 'invalid_identity':
      return `The ${fieldLabel(why.field)} "${why.name}" is not a name Kubernetes could have: lowercase letters, digits and dashes.`;
  }
}

/** Why no registration plan was prepared — every arm a typed, truthful end. */
export function noRegistrationLine(why: NoRegistration): string {
  switch (why.why) {
    case 'invalid_name':
      return `The name "${why.name}" is not a valid registration name.`;
    case 'name_taken':
      return `An Application named ${why.name} already exists — nothing was prepared.`;
    case 'coverage_unverified':
      return `The repository ${why.repo} has no verified credential coverage, and the confirmed gate asks for one. Nothing was prepared.`;
    case 'coverage_uncovered':
      return `No stored credential covers ${why.repo}. Nothing was prepared.`;
    case 'identity_mismatch':
      return `The registration's identity disagreed with itself (${why.name} against the derived ${why.derived}). Nothing was prepared.`;
    case 'wrong_target':
      return `The registration was prepared on ${why.carried}, but this view acts on ${why.expected}. Nothing was prepared.`;
  }
}

/** Why the reachability check could not be asked at all. */
export function probeUnavailableLine(why: ProbeUnavailable, repo: string): string {
  switch (why) {
    case 'no_git':
      return 'The reachability check could not run: git is not available on this machine. Skip the check, or install git.';
    case 'timeout':
      return 'The reachability check did not answer in time. Nothing was prepared.';
    case 'unsafe_form':
      return `The repository ${repo} cannot be checked safely (embedded credentials or an unusual form). Skip the check to register without it.`;
  }
}

/**
 * A prepared answer that is not a plan: the typed end, in one sentence. The type excludes
 * the `ready` arm — a ready plan is never a refusal, and this function never sees one.
 */
export function preparedRefusalLine(
  prepared: Exclude<AppAddPrepared, { prepare: 'ready' }>,
): string {
  switch (prepared.prepare) {
    case 'refused':
      return noRegistrationLine(prepared.why);
    case 'invalid':
      return formRefusalLine(prepared.why);
    case 'unreachable':
      return `The repository ${prepared.repo} did not answer the reachability check. Skip the check to register without it, or fix the repository.`;
    case 'probe_unavailable':
      return probeUnavailableLine(prepared.why, prepared.repo);
  }
}

/**
 * The execute's typed answer, decoded from the operation's result — VALIDATED, not cast:
 * every arm's required fields must be present and well-shaped (a `created` without its
 * name, a `created` whose notice is not the one typed notice with a repo, a `refused`
 * whose why is not a NoRegistration arm with its own fields), or the result is null —
 * a result this mount cannot read is never guessed into an arm, least of all into a
 * success.
 */
export function appliedOf(result: JsonValue): RegistrationApplied | null {
  if (typeof result !== 'object' || result === null) return null;
  const record = result as Record<string, unknown>;
  const isName = (value: unknown): value is string => typeof value === 'string' && value !== '';
  switch (record.applied) {
    case 'created': {
      if (!isName(record.name)) return null;
      const notice = record.notice;
      // No notice key and null are the same fact — no advisory fired (Rust serializes
      // its None as null; the mock omits the key) — and neither invents a claim.
      if (notice === undefined || notice === null) {
        return { applied: 'created', name: record.name, notice: null };
      }
      if (typeof notice !== 'object' || notice === null) return null;
      const n = notice as Record<string, unknown>;
      if (n.notice !== 'no_matching_creds' || !isName(n.repo)) return null;
      return {
        applied: 'created',
        name: record.name,
        notice: { notice: 'no_matching_creds', repo: n.repo },
      };
    }
    case 'already_exists':
    case 'unknown':
      return isName(record.name) ? (result as RegistrationApplied) : null;
    case 'refused': {
      const why = record.why;
      if (typeof why !== 'object' || why === null) return null;
      const w = why as Record<string, unknown>;
      switch (w.why) {
        case 'invalid_name':
        case 'name_taken':
          return isName(w.name) ? (result as RegistrationApplied) : null;
        case 'coverage_unverified':
        case 'coverage_uncovered':
          return isName(w.repo) ? (result as RegistrationApplied) : null;
        case 'identity_mismatch':
          return isName(w.name) && isName(w.derived) ? (result as RegistrationApplied) : null;
        case 'wrong_target':
          return isName(w.expected) && isName(w.carried) ? (result as RegistrationApplied) : null;
        default:
          return null;
      }
    }
    default:
      return null;
  }
}

/** The one success's toast: created, said for the AppProject this exact reviewed form chose —
 * the Applications list shows only 'apps', so another project's registration is told apart
 * from that list, never silently missing from it. The advisory notice, when it fired, rides
 * as what it is — no coverage claim. */
export function appliedToastMessage(
  applied: Extract<RegistrationApplied, { applied: 'created' }>,
  project: AppProject,
): string {
  const head =
    project === 'apps'
      ? `Registered ${applied.name}.`
      : `Registered ${applied.name} in AppProject ${project}. The Applications list shows only AppProject 'apps' — this registration will not appear there.`;
  const notice =
    applied.notice === null
      ? ''
      : ` No credential covering ${applied.notice.repo} was found — the registration carries no confirmed coverage.`;
  return `${head}${notice}`;
}

/** A completed execute that did not create: the verdict, never a success. */
export function appliedFailureLine(
  applied: Exclude<RegistrationApplied, { applied: 'created' }>,
): string {
  switch (applied.applied) {
    case 'already_exists':
      return `A registration named ${applied.name} already exists — nothing was created.`;
    case 'unknown':
      return `The outcome is unknown: the create was dispatched, but whether ${applied.name} now exists is not known. Nothing was retried — check the Applications list.`;
    case 'refused':
      return noRegistrationLine(applied.why);
  }
}
