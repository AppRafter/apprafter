// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The standalone Scaffold's typed verdicts, in words (WI-1135): the STANDALONE prepare's
// refusals (generated/StandaloneScaffoldRefusal — the shell's `unknown_runtime` arm beside
// Core's own `NoStandaloneScaffold`), the run's typed `StandaloneScaffoldGenerated` with its
// verified receipt (the manifest's created/replaced fact, the legacy module's EXACT cleanup
// — full, partial or absent — and the `.gitignore` effect), and the validated decoders the
// panel decodes a run's raw result through. Every refusal is a typed end with nothing
// touched; `done` is the ONE success; `written_but_unverified` names the file that now
// exists and is never dressed up as one; a partial cleanup names what remains. Nothing here
// runs: no IPC, no React, no state — the flow (ScaffoldFlow.tsx) decides where a sentence
// shows, this module decides what it says.
//
// The `.gitignore` sentences are the Add path's own (add/words.ts) — the SAME review and
// receipt both doors show, so the two doors can never disagree about one effect.
import type { GitignorePlan } from '../../../ipc/generated/GitignorePlan';
import type { LegacyCleanupDone } from '../../../ipc/generated/LegacyCleanupDone';
import type { ManifestDone } from '../../../ipc/generated/ManifestDone';
import type { NoStandaloneScaffold } from '../../../ipc/generated/NoStandaloneScaffold';
import type { StandaloneScaffoldGenerated } from '../../../ipc/generated/StandaloneScaffoldGenerated';
import type { StandaloneScaffoldRefusal } from '../../../ipc/generated/StandaloneScaffoldRefusal';
import type { JsonValue } from '../../../ipc/generated/serde_json/JsonValue';
import type { UiError } from '../../../ipc/generated/UiError';
import { gitignoreDoneLine, gitignoreDoneOf } from '../add/words';

/** A codeless message, as the ErrorPanel and a note show one (the Add mount's own shape). */
export const plainError = (message: string): UiError => ({
  code: null,
  message,
  help: null,
  causes: [],
  fields: {},
});

/** Why Core refused to plan or run one standalone scaffold, in one sentence: nothing was touched. */
export function noStandaloneScaffoldLine(why: NoStandaloneScaffold): string {
  switch (why.why) {
    case 'project_missing':
      return `The folder ${why.path} is not a readable project folder — nothing was planned, nothing was touched.`;
    case 'project_changed':
      return `The folder ${why.path} changed while the plan was made — nothing was written.`;
    case 'manifest_exists':
      return `A manifest already exists at ${why.path} — nothing was written over it.`;
    case 'nothing_to_replace':
      return `There is no manifest at ${why.path} to replace — nothing was written.`;
    case 'manifest_not_regular':
      return `The destination ${why.path} is not a regular file (${why.detail}) — nothing was written.`;
    case 'manifest_unreadable':
      return `The manifest at ${why.path} could not be read to bind its bytes (${why.detail}) — nothing was written.`;
    case 'replacement_changed':
      return `The manifest at ${why.path} no longer matches the reviewed bytes (${why.detail}) — the replace was refused, and the file stands exactly as it was found.`;
    case 'escape':
      return `The destination escapes the selected folder through a symlink (${why.path}) — nothing was written.`;
    case 'manifest_parent_blocked':
      return `The manifest's parent (${why.path}) could not be created — nothing was written.`;
    case 'legacy_module_symlink':
      return `The legacy module holds a symlink (${why.path}) — nothing was removed, nothing was written.`;
    case 'legacy_module_unsupported':
      return `The legacy module holds an entry this cleanup cannot carry (${why.path}, ${why.detail}) — nothing was removed, nothing was written.`;
    case 'legacy_module_unmeasurable':
      return `The legacy module could not be measured at ${why.path} (${why.detail}) — nothing was removed, nothing was written.`;
    case 'legacy_module_changed':
      return `The legacy module no longer matches the review at ${why.path} (${why.detail}) — the cleanup was refused: nothing was removed, nothing was written.`;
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

/** Why no standalone plan exists at all, in one sentence: every arm a typed, truthful end. */
export function standaloneRefusalLine(refusal: StandaloneScaffoldRefusal): string {
  if ('slug' in refusal) {
    return `Runtime "${refusal.slug}" is not one the shared registry knows (${refusal.supported.join(', ')}). The choices come from the registry's own list; nothing was planned.`;
  }
  return noStandaloneScaffoldLine(refusal);
}

/**
 * The standalone preview's `.gitignore` effect, NAMING THE EXACT ENTRY where one is
 * involved — the review the CLI's own walk shows beside it never spells the literal, and
 * this door does (the core's `GITIGNORE_LOCAL_LINE`, `.apprafter/local/`): Append says the
 * entry and its own-line/newline-separator shape (a leading newline goes in only when the
 * file does not end with one — the core's `lead`), Keep says the entry is already there.
 * The receipt stays the Add path's own words (gitignoreDoneLine) — only the PREVIEW is
 * this door's. Core and Add are not changed by any of this.
 */
export function standaloneGitignorePreviewLine(plan: GitignorePlan): string {
  switch (plan.gitignore) {
    case 'append':
      return '.gitignore is here: the review plans to append the one apprafter local entry — the exact line `.apprafter/local/` on its own line (a newline separator goes in first when the file does not end with one).';
    case 'keep':
      return '.gitignore already carries the apprafter local entry (`.apprafter/local/`): nothing changes in it.';
    case 'absent':
      return 'There is no .gitignore here: none is created.';
    case 'skipped_symlink':
      return '.gitignore is a symlink: it is left alone.';
    case 'unreadable':
      return `.gitignore could not be inspected (${plan.detail}); what write time does is re-checked on the disk as it is then.`;
  }
}

/** The receipt for the legacy module: every reviewed entry's fate, a partial stop named. */
export function legacyCleanupLine(done: LegacyCleanupDone): string {
  switch (done.cleanup) {
    case 'absent':
      return 'No legacy vendored module was there: nothing needed removing.';
    case 'removed':
      return `The stale vendored module was removed — ${done.removed.length} ${done.removed.length === 1 ? 'path' : 'paths'}, children first: ${done.removed.join(', ')}.`;
    case 'partial':
      return `The cleanup stopped part-way: ${done.removed.length} ${done.removed.length === 1 ? 'path' : 'paths'} removed (${done.removed.join(', ')}); ${done.remained.length} reviewed ${done.remained.length === 1 ? 'path remains' : 'paths remain'}, untouched as this call last saw them (${done.detail}).`;
    case 'not_attempted':
      return `The legacy cleanup was not attempted: ${done.detail}. The reviewed paths stand exactly as they were.`;
  }
}

/** The receipt for the manifest: the verified created-or-replaced fact. */
export function manifestDoneLine(done: ManifestDone): string {
  return done.manifest === 'created'
    ? `Created ${done.path}, verified byte for byte against the confirmed review.`
    : `Replaced ${done.path}, verified byte for byte against the confirmed review.`;
}

const isText = (value: unknown): value is string => typeof value === 'string';

/** A wire's `ManifestDone`-shaped value, validated arm by arm; null is unreadable. */
export function manifestDoneOf(value: unknown): ManifestDone | null {
  if (typeof value !== 'object' || value === null) return null;
  const record = value as Record<string, unknown>;
  switch (record.manifest) {
    case 'created':
    case 'replaced':
      return isText(record.path) && isText(record.content)
        ? { manifest: record.manifest, path: record.path, content: record.content }
        : null;
    default:
      return null;
  }
}

/** A wire's `LegacyCleanupDone`-shaped value, validated arm by arm; null is unreadable. */
export function legacyCleanupDoneOf(value: unknown): LegacyCleanupDone | null {
  if (typeof value !== 'object' || value === null) return null;
  const record = value as Record<string, unknown>;
  const isTexts = (value: unknown): value is string[] =>
    Array.isArray(value) && value.every(isText);
  switch (record.cleanup) {
    case 'absent':
      return { cleanup: 'absent' };
    case 'removed':
      return isTexts(record.removed) ? { cleanup: 'removed', removed: record.removed } : null;
    case 'partial':
      return isTexts(record.removed) && isTexts(record.remained) && isText(record.detail)
        ? {
            cleanup: 'partial',
            removed: record.removed,
            remained: record.remained,
            detail: record.detail,
          }
        : null;
    case 'not_attempted':
      return isText(record.detail) ? { cleanup: 'not_attempted', detail: record.detail } : null;
    default:
      return null;
  }
}

/** A wire's `NoStandaloneScaffold`-shaped value, validated arm by arm; null is unreadable. */
export function noStandaloneScaffoldOf(value: unknown): NoStandaloneScaffold | null {
  if (typeof value !== 'object' || value === null) return null;
  const record = value as Record<string, unknown>;
  switch (record.why) {
    case 'project_missing':
    case 'project_changed':
    case 'manifest_exists':
    case 'nothing_to_replace':
    case 'escape':
    case 'manifest_parent_blocked':
    case 'legacy_module_symlink':
      return isText(record.path)
        ? ({ why: record.why, path: record.path } as NoStandaloneScaffold)
        : null;
    case 'manifest_not_regular':
    case 'manifest_unreadable':
    case 'replacement_changed':
    case 'legacy_module_unsupported':
    case 'legacy_module_unmeasurable':
    case 'legacy_module_changed':
      return isText(record.path) && isText(record.detail)
        ? ({ why: record.why, path: record.path, detail: record.detail } as NoStandaloneScaffold)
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
 * The confirmed standalone run's typed answer, decoded from the operation's result —
 * VALIDATED, not cast: every arm's required fields must be present and well-shaped (a
 * `done` without its verified manifest fact, a partial without the path that now exists,
 * a refusal without its typed why — none is ever reshaped into a success), or the result
 * is null and the panel claims nothing either way.
 */
export function standaloneGeneratedOf(result: JsonValue): StandaloneScaffoldGenerated | null {
  if (typeof result !== 'object' || result === null) return null;
  const record = result as Record<string, unknown>;
  switch (record.generate) {
    case 'done': {
      if (typeof record.outcome !== 'object' || record.outcome === null) return null;
      const outcome = record.outcome as Record<string, unknown>;
      const manifest = manifestDoneOf(outcome.manifest);
      const cleanup = legacyCleanupDoneOf(outcome.cleanup);
      const gitignore = gitignoreDoneOf(outcome.gitignore);
      if (manifest === null || cleanup === null || gitignore === null) return null;
      return { generate: 'done', outcome: { manifest, cleanup, gitignore } };
    }
    case 'written_but_unverified': {
      if (!isText(record.path) || !isText(record.detail)) return null;
      const cleanup = legacyCleanupDoneOf(record.cleanup);
      const gitignore = gitignoreDoneOf(record.gitignore);
      if (cleanup === null || gitignore === null) return null;
      return {
        generate: 'written_but_unverified',
        path: record.path,
        detail: record.detail,
        cleanup,
        gitignore,
      };
    }
    case 'refused': {
      const why = noStandaloneScaffoldOf(record.why);
      return why === null ? null : { generate: 'refused', why };
    }
    default:
      return null;
  }
}

/** The result panel's heading for each decoded arm: `done` is the ONE success. */
export function standaloneGeneratedHeadline(generated: StandaloneScaffoldGenerated): string {
  switch (generated.generate) {
    case 'done':
      return 'The manifest is written and verified';
    case 'written_but_unverified':
      return 'The manifest was written, but it could not be verified';
    case 'refused':
      return 'Nothing was written';
  }
}

/** The decoded arm's own sentences: the receipt, or the refusal, in its own words. */
export function standaloneGeneratedLine(generated: StandaloneScaffoldGenerated): string {
  switch (generated.generate) {
    case 'done':
      return `${manifestDoneLine(generated.outcome.manifest)} ${legacyCleanupLine(generated.outcome.cleanup)} ${gitignoreDoneLine(generated.outcome.gitignore)} Nothing was registered, committed or pushed.`;
    case 'written_but_unverified':
      return `${generated.path} now exists, but its bytes could not be reread: ${generated.detail}. ${legacyCleanupLine(generated.cleanup)} ${gitignoreDoneLine(generated.gitignore)} Check the file before registering; nothing was registered, committed or pushed.`;
    case 'refused':
      return `${noStandaloneScaffoldLine(generated.why)} Nothing was registered, committed or pushed.`;
  }
}

// --- The verified receipt's way on (WI-1167): the CLI's "Next steps" (app_scaffold.rs),
// said from the receipt's existing facts alone. The wire's typed receipt (generated/
// ManifestDone) carries no image fact, so the fact used is the manifest's own generated
// `image:` field, read out of the exact bytes the run verified — never an arbitrary
// substring match over the file, and never a claim about git, credentials or CI.

/** The fill-in literal the renderer bakes into the image ref when none could be derived
 *  from the project's git origin (cli-core's own placeholder). */
export const SCAFFOLD_IMAGE_PLACEHOLDER = 'REPLACE-ME';

/**
 * The generated manifest's `image: "…"` value, read from the exact verified bytes. Null
 * when the bytes declare no image field at all: nothing is then claimed about the ref
 * either way.
 */
export function generatedImageRef(content: string): string | null {
  const match = content.match(/^[ \t]*image:[ \t]*"([^"]*)"/m);
  return match === null ? null : (match[1] ?? null);
}

/** The image field's own placeholder test — decided from the field's value alone. */
export const imageRefIsPlaceholder = (imageRef: string): boolean =>
  imageRef.includes(SCAFFOLD_IMAGE_PLACEHOLDER);

/**
 * The successful scaffold's next steps, in the CLI's own order: step 1 distinguishes a
 * still-placeholder image ref (edit and replace it) from a derived one (verify its host
 * and name against what CI publishes), decided from the receipt's actual image field;
 * then validate, commit + push, register — each naming the door this app really offers.
 * No credentials are named, and no commit, push or registration is claimed: the panel's
 * own receipt already says none of the three happened here.
 */
export function scaffoldNextSteps(done: ManifestDone): readonly string[] {
  const imageRef = generatedImageRef(done.content);
  const first =
    imageRef === null
      ? `1. Open ${done.path} and write the image ref your CI publishes; tune the ports.`
      : imageRefIsPlaceholder(imageRef)
        ? `1. Edit ${done.path} — replace the ${SCAFFOLD_IMAGE_PLACEHOLDER} placeholder in the image ref (it reads ${imageRef}); tune the ports.`
        : `1. Verify the derived image ref (it reads ${imageRef}) in ${done.path} matches what your CI publishes (host and name); tune the ports.`;
  return [
    first,
    '2. Validate it — the Validate manifest door beside this one renders and checks the same folder.',
    '3. Commit and push the manifest with your own git tooling — nothing here commits or pushes.',
    '4. Register it — Add application turns this manifest into an Argo CD registration.',
  ];
}
