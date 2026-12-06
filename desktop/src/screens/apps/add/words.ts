// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Add-application mount's typed verdicts, in words (WI-1086): every prepared/execute
// answer the wire can carry — the form gate's refusals, the registration prepare's typed
// ends (generated/AppAddPrepared), the confirmed execute's `RegistrationApplied`, and the
// LOCAL Generate's answers (WI-1091: the scaffold prepare's refusals, the planned
// `.gitignore` effect, and the run's typed `LocalScaffoldGenerated`) — gets its own honest
// sentence, and nothing is ever dressed up as a success that is not one. `created` is the
// ONE registration success; `done` is the ONE generate success (the verified write), and
// `written_but_unverified` and every refusal say so. The advisory present-mode notice rides
// the created toast without ever becoming a coverage claim: it says only that no matching
// credential was found.
//
// Pure words: no IPC, no React, no state. The flow (AddAppFlow.tsx) decides where a
// sentence shows; this module decides what it says.
import type { AppAddFormRefusal } from '../../../ipc/generated/AppAddFormRefusal';
import type { AppAddPrepared } from '../../../ipc/generated/AppAddPrepared';
import type { GitignoreDone } from '../../../ipc/generated/GitignoreDone';
import type { GitignorePlan } from '../../../ipc/generated/GitignorePlan';
import type { LocalScaffoldGenerated } from '../../../ipc/generated/LocalScaffoldGenerated';
import type { LocalScaffoldRefusal } from '../../../ipc/generated/LocalScaffoldRefusal';
import type { NoLocalManifest } from '../../../ipc/generated/NoLocalManifest';
import type { NoRegistration } from '../../../ipc/generated/NoRegistration';
import type { ProbeUnavailable } from '../../../ipc/generated/ProbeUnavailable';
import type { RegistrationApplied } from '../../../ipc/generated/RegistrationApplied';
import type { RegistrationCoverageSetup } from '../../../ipc/generated/RegistrationCoverageSetup';
import type { RegistrationNotice } from '../../../ipc/generated/RegistrationNotice';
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

/** Why no registration plan was prepared — every arm a typed, truthful end. The two
 * coverage arms carry the remedy's SHAPE (WI-1165): an existing-but-unverified
 * credential is validated, not registered twice; nothing covering names the supported
 * setup and the same-target rule. The words name the CLI's own commands — the wizard
 * never asks for a token. `target` is the selected target the prepare ran on, when the
 * caller has it. */
export function noRegistrationLine(why: NoRegistration, target?: string): string {
  switch (why.why) {
    case 'invalid_name':
      return `The name "${why.name}" is not a valid registration name.`;
    case 'name_taken':
      return `An Application named ${why.name} already exists — nothing was prepared.`;
    case 'coverage_unverified':
      return `The repository ${why.repo} has no verified credential coverage, and the confirmed gate asks for one. Nothing was created. A credential already covers it but none reports GitValid=True — validate the one that is there, do not register a second: \`apprafter repo creds list\` names it, \`apprafter repo creds show <name>\` reads its verdict, \`apprafter repo creds rotate <name>\` re-seals a stale token.`;
    case 'coverage_uncovered':
      return `No stored credential covers ${why.repo}. Nothing was created. Register one from your terminal — \`${CREDS_ADD_SHAPE}\` prompts for the token, masked${targetLine(target)} — and the provider steps are in the private-repos guide: ${PRIVATE_REPO_DOCS}.`;
    case 'identity_mismatch':
      return `The registration's identity disagreed with itself (${why.name} against the derived ${why.derived}). Nothing was prepared.`;
    case 'wrong_target':
      return `The registration was prepared on ${why.carried}, but this view acts on ${why.expected}. Nothing was prepared.`;
  }
}

/** The same-target clause for a terminal remedy: how to make the Add's own target the
 * CLI's active one. The target name is substituted into shown syntax only when it is
 * plainly inert (an app-managed `[A-Za-z0-9-]` name); anything else is named, not run. */
function targetLine(target: string | undefined): string {
  if (target === undefined || target === '') return '';
  return CONSERVATIVE_TARGET.test(target)
    ? ` — run it against target ${target} (if another target is active, \`apprafter target use ${target}\` switches first)`
    : ` — run it against target ${target} (switch the CLI's active target with \`apprafter target use\` first)`;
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
 * `target` is the selected target the prepare ran on, when the caller has it — the
 * coverage arms' terminal remedy says the same-target rule with it.
 */
export function preparedRefusalLine(
  prepared: Exclude<AppAddPrepared, { prepare: 'ready' }>,
  target?: string,
): string {
  switch (prepared.prepare) {
    case 'refused':
      return noRegistrationLine(prepared.why, target);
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
      // The remedy setup (WI-1165): null or an absent key is the OLD payload's
      // fact — the notice names the gap without the concrete setup — and a
      // malformed setup makes the whole notice unreadable, never a guessed one.
      const setup = coverageSetupOf(n.setup);
      if (n.setup !== undefined && n.setup !== null && setup === null) return null;
      return {
        applied: 'created',
        name: record.name,
        notice: { notice: 'no_matching_creds', repo: n.repo, setup },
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

// --- The coverage notice's concrete remedy (WI-1165) -------------------------------------
// --- the persistent receipt's words, over the shared typed setup. ------------------------

/**
 * The stable private-repos guide both surfaces point at (the core's
 * `register::remedy::PRIVATE_REPO_DOCS`, verified in mkdocs.yml's nav): the per-provider
 * token scopes, the classic-PAT rule and the verify/rotate walkthrough.
 */
export const PRIVATE_REPO_DOCS =
  'https://docs.apprafter.dev/dev-guide/private-repos-and-registries/';

/**
 * A wire's `RegistrationCoverageSetup`-shaped value, validated arm by arm; `null` and an
 * absent key are the same fact — no setup rides this notice (an older payload, or a
 * remote whose form yields none) — and a malformed value returns null so the caller can
 * refuse the whole notice rather than render a guessed remedy.
 */
export function coverageSetupOf(value: unknown): RegistrationCoverageSetup | null {
  if (value === undefined || value === null) return null;
  if (typeof value !== 'object') return null;
  const s = value as Record<string, unknown>;
  if (!isText(s.suggestedName) || !isText(s.urlPrefix)) return null;
  if (s.patCreationUrl !== null && !isText(s.patCreationUrl)) return null;
  if (!Array.isArray(s.readScopes) || !s.readScopes.every(isText)) return null;
  return {
    suggestedName: s.suggestedName,
    urlPrefix: s.urlPrefix,
    patCreationUrl: s.patCreationUrl as string | null,
    readScopes: s.readScopes as string[],
  };
}

/**
 * Conservative runnability (WI-1165): the setup's name and prefix are DERIVED FROM THE
 * REPO's remote — untrusted input. They may be substituted into a command shown as
 * runnable only when they are plainly inert: the name a DNS-1123 label, the prefix a
 * bare `https://host/org` pair (letters, digits, dots, dashes, an optional port) with
 * no userinfo, query, fragment, whitespace or shell metacharacter. Anything else —
 * anything the remote could have smuggled a `$(`, a backtick, a quote, a `;` into —
 * shows as plain labelled facts beside the trusted static command shape instead.
 */
export function conservativeSetup(setup: RegistrationCoverageSetup): boolean {
  return CONSERVATIVE_NAME.test(setup.suggestedName) && CONSERVATIVE_PREFIX.test(setup.urlPrefix);
}

const CONSERVATIVE_NAME = /^[a-z0-9]([a-z0-9-]{0,61}[a-z0-9])?$/;
const CONSERVATIVE_PREFIX =
  /^https:\/\/[a-z0-9]([a-z0-9-]*[a-z0-9])?(\.[a-z0-9]([a-z0-9-]*[a-z0-9])?)+(:\d{1,5})?\/[a-z0-9][a-z0-9._-]*$/i;
const CONSERVATIVE_TARGET = /^[a-z0-9]([a-z0-9-]{0,62}[a-z0-9])?$/i;

/** The trusted static command shape — placeholders only, never repo-derived values. */
const CREDS_ADD_SHAPE = 'apprafter repo creds add <name> --url-prefix <prefix>';

/** What the persistent receipt (WI-1165) says: the created fact, the honest gap, and
 * the concrete remedy — the provider's safe PAT page, the read access the token needs,
 * the suggested name and org-level prefix. The terminal remedy OMITS `--token` on
 * purpose: `repo creds add` prompts for it in the operator's own terminal, masked, so
 * no token is ever asked for or carried here. The receipt stands until the operator
 * dismisses it — a useful persistent receipt, not a transient toast alone. */
export interface NoticeReceiptWords {
  /** The success fact, first: what was created. */
  readonly headline: string;
  /** The honest gap: no matching credential, said without a coverage claim. */
  readonly gap: string;
  /** The provider's own PAT-creation page, when known and safe to show as a fact. */
  readonly patUrl: string | null;
  /** The read access the token needs, in the provider's own scope names. */
  readonly scopes: readonly string[];
  /** The derived credential name — a labelled fact, shown even when not runnable. */
  readonly suggestedName: string | null;
  /** The derived org-level URL prefix — a labelled fact, shown even when not runnable. */
  readonly urlPrefix: string | null;
  /** The command shown as runnable: conservative name/prefix substituted, no `--token`. */
  readonly command: string | null;
  /** The trusted static command shape: placeholders, never repo-derived values. */
  readonly commandShape: string;
  /** The same-target sentence: the credential lands on the cluster the Add ran on. */
  readonly targetLine: string;
  /** The pointed documentation line. */
  readonly docs: string;
}

/**
 * The receipt's words for a created registration's notice, or `null` when no notice
 * fired (nothing to say beyond the toast). The target is the Add's own selected
 * target: the credential must be registered against the SAME cluster, and `repo creds
 * add` acts on the CLI's active target.
 */
export function noticeReceiptWords(
  notice: RegistrationNotice,
  name: string,
  target: string,
): NoticeReceiptWords {
  const gap = `No credential covering ${notice.repo} was found — the registration carries no confirmed coverage.`;
  const targetLine = CONSERVATIVE_TARGET.test(target)
    ? `Run it against the same target as this Add: if ${target} is not the CLI's active target, \`apprafter target use ${target}\` switches first.`
    : `Run it against the same target as this Add (target ${target}): switch the CLI's active target with \`apprafter target use\` first.`;
  const docs = `Provider token scopes and examples: ${PRIVATE_REPO_DOCS}`;
  if (notice.setup === null) {
    return {
      headline: `Registered ${name}.`,
      gap,
      patUrl: null,
      scopes: [],
      suggestedName: null,
      urlPrefix: null,
      command: null,
      commandShape: CREDS_ADD_SHAPE,
      targetLine,
      docs,
    };
  }
  const setup = notice.setup;
  const runnable = conservativeSetup(setup);
  return {
    headline: `Registered ${name}.`,
    gap,
    // The PAT page is a provider URL built from the remote's host; it is shown as
    // a fact only with the rest of the conservative setup — never alone.
    patUrl: runnable ? setup.patCreationUrl : null,
    scopes: setup.readScopes,
    suggestedName: setup.suggestedName,
    urlPrefix: setup.urlPrefix,
    command: runnable
      ? `apprafter repo creds add ${setup.suggestedName} --url-prefix ${setup.urlPrefix}`
      : null,
    commandShape: CREDS_ADD_SHAPE,
    targetLine,
    docs,
  };
}

/** A completed execute that did not create: the verdict, never a success. `target` is the
 * selected target the plan was prepared and re-checked on — the refused arm's coverage
 * remedies name it, exactly as the prepare-time ones do (WI-1165 review). */
export function appliedFailureLine(
  applied: Exclude<RegistrationApplied, { applied: 'created' }>,
  target?: string,
): string {
  switch (applied.applied) {
    case 'already_exists':
      return `A registration named ${applied.name} already exists — nothing was created.`;
    case 'unknown':
      return `The outcome is unknown: the create was dispatched, but whether ${applied.name} now exists is not known. Nothing was retried — check the Applications list.`;
    case 'refused':
      return noRegistrationLine(applied.why, target);
  }
}

// --- The LOCAL Generate's verdicts (WI-1091): the scaffold prepare's typed refusals, the
// --- planned and actual `.gitignore` effects, and the run's `LocalScaffoldGenerated`,
// --- decoded VALIDATED like `appliedOf` — a result this mount cannot read is never
// --- guessed into an arm, least of all into a success.

/** Why Core refused to plan a local manifest, in one sentence: nothing was touched. */
export function noLocalManifestLine(why: NoLocalManifest): string {
  switch (why.why) {
    case 'project_missing':
      return `The folder ${why.path} is not a readable project folder — nothing was planned, nothing was touched.`;
    case 'project_changed':
      return `The folder ${why.path} changed while the plan was made — nothing was written.`;
    case 'manifest_exists':
      return `A manifest already exists at ${why.path} — nothing was written over it.`;
    case 'vendored_module':
      return `A vendored apprafter module (${why.path}) holds this project's CUE — the manifest was not generated over it.`;
    case 'escape':
      return `The destination escapes the selected folder through a symlink (${why.path}) — nothing was written.`;
    case 'manifest_parent_blocked':
      return `The manifest's parent (${why.path}) could not be created — nothing was written.`;
    case 'invalid_name':
      return `The name "${why.name}" is not a name Kubernetes could have: lowercase letters, digits and dashes.`;
    case 'invalid_namespace':
      return `The namespace "${why.namespace}" is not a name Kubernetes could have: lowercase letters, digits and dashes.`;
    case 'unknown_need':
      return `"${why.value}" is not a need the closed set knows (${why.supported.join(', ')}).`;
    case 'render':
      return `The manifest could not be rendered: ${why.detail}. Nothing was written.`;
  }
}

/** Why no local plan exists at all, in one sentence: every arm a typed, truthful end. */
export function scaffoldRefusalLine(refusal: LocalScaffoldRefusal): string {
  if ('slug' in refusal) {
    return `Runtime "${refusal.slug}" is not one the shared registry knows (${refusal.supported.join(', ')}). The choices come from the registry's own list; nothing was planned.`;
  }
  return noLocalManifestLine(refusal);
}

/** The reviewed `.gitignore` PREVIEW, in one clause (what actually happens is re-checked). */
export function gitignorePlannedLine(plan: GitignorePlan): string {
  switch (plan.gitignore) {
    case 'append':
      return '.gitignore is here: the review plans to append the one apprafter local line to it.';
    case 'keep':
      return '.gitignore already ignores the folder: nothing changes in it.';
    case 'absent':
      return 'There is no .gitignore here: none is created.';
    case 'skipped_symlink':
      return '.gitignore is a symlink: it is left alone.';
    case 'unreadable':
      return `.gitignore could not be inspected (${plan.detail}); what write time does is re-checked on the disk as it is then.`;
  }
}

/** What generate ACTUALLY did to `.gitignore`, in one sentence. */
export function gitignoreDoneLine(done: GitignoreDone): string {
  switch (done.gitignore) {
    case 'appended':
      return '.gitignore was appended: it now carries the apprafter local line.';
    case 'keep':
      return '.gitignore already ignored the folder: it is unchanged.';
    case 'absent':
      return 'There is no .gitignore: none was created.';
    case 'skipped_symlink':
      return '.gitignore is a symlink: it was left alone.';
    case 'failed':
      return `.gitignore was not touched: ${done.detail}.`;
    case 'state_changed':
      return `.gitignore changed since the review (planned: ${done.planned}; found: ${done.current}), so the reviewed append was not made.`;
  }
}

const isText = (value: unknown): value is string => typeof value === 'string';

/** A wire's `GitignoreDone`-shaped value, validated arm by arm; null is unreadable. */
export function gitignoreDoneOf(value: unknown): GitignoreDone | null {
  if (typeof value !== 'object' || value === null) return null;
  const record = value as Record<string, unknown>;
  switch (record.gitignore) {
    case 'appended':
    case 'keep':
    case 'absent':
    case 'skipped_symlink':
      return { gitignore: record.gitignore };
    case 'failed':
      return isText(record.detail) ? { gitignore: 'failed', detail: record.detail } : null;
    case 'state_changed':
      return isText(record.planned) && isText(record.current)
        ? { gitignore: 'state_changed', planned: record.planned, current: record.current }
        : null;
    default:
      return null;
  }
}

/** A wire's `NoLocalManifest`-shaped value, validated arm by arm; null is unreadable. */
export function noLocalManifestOf(value: unknown): NoLocalManifest | null {
  if (typeof value !== 'object' || value === null) return null;
  const record = value as Record<string, unknown>;
  switch (record.why) {
    case 'project_missing':
    case 'project_changed':
    case 'manifest_exists':
    case 'vendored_module':
    case 'escape':
    case 'manifest_parent_blocked':
      return isText(record.path)
        ? ({ why: record.why, path: record.path } as NoLocalManifest)
        : null;
    case 'invalid_name':
      return isText(record.name) ? { why: 'invalid_name', name: record.name } : null;
    case 'invalid_namespace':
      return isText(record.namespace)
        ? { why: 'invalid_namespace', namespace: record.namespace }
        : null;
    case 'unknown_need':
      return isText(record.value) &&
        Array.isArray(record.supported) &&
        record.supported.every(isText)
        ? { why: 'unknown_need', value: record.value, supported: record.supported }
        : null;
    case 'render':
      return isText(record.detail) ? { why: 'render', detail: record.detail } : null;
    default:
      return null;
  }
}

/**
 * The confirmed generate run's typed answer, decoded from the operation's result —
 * VALIDATED, not cast: every arm's required fields must be present and well-shaped, or the
 * result is null. A `done` without its verified content, a partial without the path that
 * now exists, a refusal without its typed why — none is ever reshaped into a success.
 */
export function generatedOf(result: JsonValue): LocalScaffoldGenerated | null {
  if (typeof result !== 'object' || result === null) return null;
  const record = result as Record<string, unknown>;
  switch (record.generate) {
    case 'done': {
      if (typeof record.outcome !== 'object' || record.outcome === null) return null;
      const outcome = record.outcome as Record<string, unknown>;
      if (!isText(outcome.manifestPath) || !isText(outcome.manifestContent)) return null;
      const gitignore = gitignoreDoneOf(outcome.gitignore);
      if (gitignore === null) return null;
      return {
        generate: 'done',
        outcome: {
          manifestPath: outcome.manifestPath,
          manifestContent: outcome.manifestContent,
          gitignore,
        },
      };
    }
    case 'written_but_unverified': {
      if (!isText(record.path) || !isText(record.detail)) return null;
      const gitignore = gitignoreDoneOf(record.gitignore);
      if (gitignore === null) return null;
      return {
        generate: 'written_but_unverified',
        path: record.path,
        detail: record.detail,
        gitignore,
      };
    }
    case 'refused': {
      const why = noLocalManifestOf(record.why);
      return why === null ? null : { generate: 'refused', why };
    }
    default:
      return null;
  }
}

/** The result panel's heading for each decoded arm: `done` is the ONE success. */
export function generatedHeadline(generated: LocalScaffoldGenerated): string {
  switch (generated.generate) {
    case 'done':
      return 'The manifest is written and verified';
    case 'written_but_unverified':
      return 'The manifest was written, but it could not be verified';
    case 'refused':
      return 'Nothing was written';
  }
}

/** The decoded arm's own sentence, beside the file names: what the operator is told. */
export function generatedLine(generated: LocalScaffoldGenerated): string {
  switch (generated.generate) {
    case 'done':
      return `The exact reviewed bytes are on disk at ${generated.outcome.manifestPath}. ${gitignoreDoneLine(generated.outcome.gitignore)} Nothing was registered, committed or pushed.`;
    case 'written_but_unverified':
      return `${generated.path} now exists, but its bytes could not be reread: ${generated.detail}. ${gitignoreDoneLine(generated.gitignore)} Check the file before registering; nothing was registered, committed or pushed.`;
    case 'refused':
      return `${noLocalManifestLine(generated.why)} Nothing was registered, committed or pushed.`;
  }
}
