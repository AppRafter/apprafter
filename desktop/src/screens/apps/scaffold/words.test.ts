// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The standalone Scaffold's words and decoders (WI-1135), as pure facts: every typed
// refusal arm has its own truthful sentence (nothing touched, stale arms say what
// stands), the receipt says a partial cleanup exactly — what was removed AND what
// remained — and the decoders reshape nothing: an arm without its fields, a success
// without its verified fact and an unknown shape are all unreadable (null), never
// guessed into a success.
import { describe, expect, test } from 'bun:test';
import type { ManifestDone } from '../../../ipc/generated/ManifestDone';
import type { JsonValue } from '../../../ipc/generated/serde_json/JsonValue';
import {
  generatedImageRef,
  legacyCleanupDoneOf,
  legacyCleanupLine,
  manifestDoneOf,
  noStandaloneScaffoldLine,
  scaffoldNextSteps,
  standaloneGeneratedHeadline,
  standaloneGeneratedLine,
  standaloneGeneratedOf,
  standaloneGitignorePreviewLine,
  standaloneRefusalLine,
} from './words';

describe('the standalone refusals, in words (WI-1135)', () => {
  test('every typed why says nothing was touched, and the stale arms name what stands', () => {
    expect(
      noStandaloneScaffoldLine({ why: 'manifest_exists', path: '/p/apprafter/Application.cue' }),
    ).toBe(
      'A manifest already exists at /p/apprafter/Application.cue — nothing was written over it.',
    );
    expect(
      noStandaloneScaffoldLine({ why: 'nothing_to_replace', path: '/p/apprafter/Application.cue' }),
    ).toBe(
      'There is no manifest at /p/apprafter/Application.cue to replace — nothing was written.',
    );
    expect(
      noStandaloneScaffoldLine({
        why: 'replacement_changed',
        path: '/p/apprafter/Application.cue',
        detail: 'the bytes differ from the review',
      }),
    ).toBe(
      'The manifest at /p/apprafter/Application.cue no longer matches the reviewed bytes (the bytes differ from the review) — the replace was refused, and the file stands exactly as it was found.',
    );
    expect(
      noStandaloneScaffoldLine({
        why: 'legacy_module_changed',
        path: 'apprafter/cue.mod',
        detail: 'an entry is missing from the reviewed tree',
      }),
    ).toBe(
      'The legacy module no longer matches the review at apprafter/cue.mod (an entry is missing from the reviewed tree) — the cleanup was refused: nothing was removed, nothing was written.',
    );
    expect(noStandaloneScaffoldLine({ why: 'project_missing', path: '/gone' })).toContain(
      'nothing was planned, nothing was touched',
    );
    expect(noStandaloneScaffoldLine({ why: 'invalid_name', name: 'Big App' })).toContain(
      'not a name Kubernetes could have',
    );
    expect(
      noStandaloneScaffoldLine({ why: 'unknown_need', value: 'mysql', supported: ['pg', 'redis'] }),
    ).toContain('mysql');
  });

  test('the shell arm names itself unknown_runtime with the supported slugs', () => {
    expect(
      standaloneRefusalLine({
        why: 'unknown_runtime',
        slug: 'makefiles',
        supported: ['bun', 'go'],
      }),
    ).toBe(
      'Runtime "makefiles" is not one the shared registry knows (bun, go). The choices come from the registry\'s own list; nothing was planned.',
    );
    // A Core arm rides whole through the same door.
    expect(standaloneRefusalLine({ why: 'project_missing', path: '/gone' })).toContain('/gone');
  });
});

describe('the standalone preview names the exact .gitignore entry (WI-1135 review #2)', () => {
  test('Append spells the exact line and the newline-separator rule; Keep names the standing entry', () => {
    expect(standaloneGitignorePreviewLine({ gitignore: 'append' })).toBe(
      '.gitignore is here: the review plans to append the one apprafter local entry — the exact line `.apprafter/local/` on its own line (a newline separator goes in first when the file does not end with one).',
    );
    expect(standaloneGitignorePreviewLine({ gitignore: 'keep' })).toBe(
      '.gitignore already carries the apprafter local entry (`.apprafter/local/`): nothing changes in it.',
    );
    expect(standaloneGitignorePreviewLine({ gitignore: 'absent' })).toBe(
      'There is no .gitignore here: none is created.',
    );
    expect(standaloneGitignorePreviewLine({ gitignore: 'skipped_symlink' })).toContain('symlink');
    expect(standaloneGitignorePreviewLine({ gitignore: 'unreadable', detail: 'EIO' })).toContain(
      'EIO',
    );
  });
});

describe('the receipt, in words (WI-1135)', () => {
  test('a full cleanup lists what was removed, children first', () => {
    expect(
      legacyCleanupLine({
        cleanup: 'removed',
        removed: ['apprafter/cue.mod/pkg.cue', 'apprafter/cue.mod'],
      }),
    ).toBe(
      'The stale vendored module was removed — 2 paths, children first: apprafter/cue.mod/pkg.cue, apprafter/cue.mod.',
    );
  });

  test('a partial cleanup names what was removed AND what remained, never a blanket success', () => {
    const line = legacyCleanupLine({
      cleanup: 'partial',
      removed: ['apprafter/cue.mod/pkg.cue'],
      remained: ['apprafter/cue.mod'],
      detail: 'the directory could not be deleted',
    });
    expect(line).toContain('stopped part-way');
    expect(line).toContain('1 path removed (apprafter/cue.mod/pkg.cue)');
    expect(line).toContain('1 reviewed path remains');
    expect(line).toContain('untouched');
    expect(line).toContain('the directory could not be deleted');
  });

  test('absent and not_attempted are their own facts, never folded together', () => {
    expect(legacyCleanupLine({ cleanup: 'absent' })).toContain('nothing needed removing');
    expect(
      legacyCleanupLine({ cleanup: 'not_attempted', detail: 'the manifest could not be verified' }),
    ).toContain('was not attempted');
  });

  test('the manifest fact says created or replaced, verified', () => {
    expect(
      standaloneGeneratedLine({
        generate: 'done',
        outcome: {
          manifest: { manifest: 'created', path: '/p/apprafter/Application.cue', content: 'x' },
          cleanup: { cleanup: 'absent' },
          gitignore: { gitignore: 'absent' },
        },
      }),
    ).toContain('Created /p/apprafter/Application.cue, verified byte for byte');
    expect(
      standaloneGeneratedLine({
        generate: 'done',
        outcome: {
          manifest: { manifest: 'replaced', path: '/p/apprafter/Application.cue', content: 'x' },
          cleanup: { cleanup: 'absent' },
          gitignore: { gitignore: 'appended' },
        },
      }),
    ).toContain('Replaced /p/apprafter/Application.cue, verified byte for byte');
  });

  test('the headlines never dress a partial or a refusal as the success', () => {
    expect(
      standaloneGeneratedHeadline({
        generate: 'done',
        outcome: {
          manifest: { manifest: 'created', path: '/p', content: 'x' },
          cleanup: { cleanup: 'absent' },
          gitignore: { gitignore: 'absent' },
        },
      }),
    ).toBe('The manifest is written and verified');
    expect(
      standaloneGeneratedHeadline({
        generate: 'written_but_unverified',
        path: '/p/apprafter/Application.cue',
        detail: 'd',
        cleanup: { cleanup: 'not_attempted', detail: 'd' },
        gitignore: { gitignore: 'failed', detail: 'd' },
      }),
    ).toBe('The manifest was written, but it could not be verified');
    expect(
      standaloneGeneratedHeadline({
        generate: 'refused',
        why: { why: 'project_missing', path: '/g' },
      }),
    ).toBe('Nothing was written');
  });
});

describe('the validated decoders (WI-1135)', () => {
  const DONE: JsonValue = {
    generate: 'done',
    outcome: {
      manifest: {
        manifest: 'replaced',
        path: '/p/apprafter/Application.cue',
        content: 'package apprafter\n',
      },
      cleanup: { cleanup: 'removed', removed: ['apprafter/cue.mod'] },
      gitignore: { gitignore: 'appended' },
    },
  } as unknown as JsonValue;

  test('a well-shaped answer decodes whole, arm by arm', () => {
    const decoded = standaloneGeneratedOf(DONE);
    expect(decoded).not.toBeNull();
    if (decoded?.generate !== 'done') throw new Error('decoded to the wrong arm');
    expect(decoded.outcome.manifest.manifest).toBe('replaced');
    expect(decoded.outcome.cleanup).toEqual({
      cleanup: 'removed',
      removed: ['apprafter/cue.mod'],
    });
    expect(decoded.outcome.gitignore).toEqual({ gitignore: 'appended' });
  });

  test('a done without its verified fact, a partial without its path and an unknown shape are unreadable', () => {
    expect(
      standaloneGeneratedOf({
        generate: 'done',
        outcome: {
          manifest: { manifest: 'created', path: '/p' },
          cleanup: { cleanup: 'absent' },
          gitignore: { gitignore: 'absent' },
        },
      } as unknown as JsonValue),
    ).toBeNull();
    expect(
      standaloneGeneratedOf({
        generate: 'written_but_unverified',
        detail: 'd',
        cleanup: { cleanup: 'not_attempted', detail: 'd' },
        gitignore: { gitignore: 'failed', detail: 'd' },
      } as unknown as JsonValue),
    ).toBeNull();
    expect(standaloneGeneratedOf({ generate: 'cancelled' } as unknown as JsonValue)).toBeNull();
    expect(standaloneGeneratedOf('nope' as unknown as JsonValue)).toBeNull();
  });

  test('a refusal decodes only with its typed why whole', () => {
    expect(
      standaloneGeneratedOf({
        generate: 'refused',
        why: { why: 'escape', path: '/link' },
      } as unknown as JsonValue),
    ).toEqual({ generate: 'refused', why: { why: 'escape', path: '/link' } });
    expect(
      standaloneGeneratedOf({
        generate: 'refused',
        why: { why: 'escape' },
      } as unknown as JsonValue),
    ).toBeNull();
    expect(
      standaloneGeneratedOf({
        generate: 'refused',
        why: { why: 'legacy_module_unmeasurable', path: 'apprafter/cue.mod', detail: 'EIO' },
      } as unknown as JsonValue),
    ).toEqual({
      generate: 'refused',
      why: { why: 'legacy_module_unmeasurable', path: 'apprafter/cue.mod', detail: 'EIO' },
    });
  });

  test('the manifest and cleanup decoders alone refuse the shapes they cannot carry', () => {
    expect(manifestDoneOf({ manifest: 'created', path: '/p' })).toBeNull();
    expect(manifestDoneOf({ manifest: 'kept', path: '/p', content: 'x' })).toBeNull();
    expect(manifestDoneOf({ manifest: 'created', path: '/p', content: 'x' })).not.toBeNull();
    expect(legacyCleanupDoneOf({ cleanup: 'partial', removed: ['a'] })).toBeNull();
    expect(
      legacyCleanupDoneOf({ cleanup: 'partial', removed: ['a'], remained: ['b'], detail: 'd' }),
    ).not.toBeNull();
  });
});

describe('scaffoldNextSteps — the verified receipt’s way on (WI-1167)', () => {
  /** The template's own shape, tab-indented exactly as cli-core renders it. */
  const bytes = (imageComment: string, imageLine: string): string =>
    [
      'package apprafter',
      '',
      'web: v1alpha1.#Application & {',
      '\tmetadata: {',
      '\t\tname: "web"',
      '\t}',
      '\tspec: base: {',
      imageComment,
      imageLine,
      '\t\treplicas: 1',
      '\t}',
      '}',
    ].join('\n');

  const doneWith = (content: string): ManifestDone => ({
    manifest: 'created',
    path: '/p/apprafter/Application.cue',
    content,
  });

  test('generatedImageRef reads the manifest’s own image field, and only it', () => {
    const content = bytes(
      '\t\t// Derived from your git origin — VERIFY before relying on it.',
      '\t\timage: "ghcr.io/acme/web:latest"',
    );
    expect(generatedImageRef(content)).toBe('ghcr.io/acme/web:latest');
    expect(generatedImageRef('package apprafter\n\nnothing: "here"')).toBeNull();
  });

  test('the placeholder receipt says to replace the placeholder in the image ref — that ref, that path', () => {
    const steps = scaffoldNextSteps(
      doneWith(
        bytes(
          '\t\t// TODO: replace `REPLACE-ME` with your registry owner / org and',
          '\t\timage: "ghcr.io/REPLACE-ME/web:latest"',
        ),
      ),
    );
    expect(steps[0]).toContain('replace');
    expect(steps[0]).toContain('REPLACE-ME');
    expect(steps[0]).toContain('ghcr.io/REPLACE-ME/web:latest');
    expect(steps[0]).toContain('/p/apprafter/Application.cue');
    expect(steps[0]).toContain('tune the ports');
    expect(steps[0]).not.toContain('derived');
  });

  test('the usable-image receipt says to verify the derived ref against what CI publishes', () => {
    const steps = scaffoldNextSteps(
      doneWith(
        bytes(
          '\t\t// Derived from your git origin — VERIFY before relying on it.',
          '\t\timage: "ghcr.io/acme/web:latest"',
        ),
      ),
    );
    expect(steps[0]).toContain('Verify the derived image ref');
    expect(steps[0]).toContain('ghcr.io/acme/web:latest');
    expect(steps[0]).toContain('CI publishes');
    expect(steps[0]).toContain('tune the ports');
    expect(steps[0]).not.toContain('replace');
  });

  test('a REPLACE-ME said outside the image field never becomes the placeholder verdict', () => {
    const steps = scaffoldNextSteps(
      doneWith(
        bytes(
          '\t\t// the operator left a note about REPLACE-ME here',
          '\t\timage: "registry.example/acme/web:latest"',
        ),
      ),
    );
    expect(steps[0]).toContain('Verify the derived image ref');
    expect(steps[0]).toContain('registry.example/acme/web:latest');
    expect(steps[0]).not.toContain('replace');
  });

  test('no image field at all claims neither derived nor placeholder', () => {
    const steps = scaffoldNextSteps(doneWith('package apprafter\n\nweb: {}\n'));
    expect(steps[0]).toContain('/p/apprafter/Application.cue');
    expect(steps[0]).toContain('image ref');
    expect(steps[0]).not.toContain('REPLACE-ME');
    expect(steps[0]).not.toContain('derived');
  });

  test('the way on is validate, commit + push, register — each a door this app really has', () => {
    const steps = scaffoldNextSteps(
      doneWith(bytes('\t\t// c', '\t\timage: "ghcr.io/acme/web:latest"')),
    );
    expect(steps).toHaveLength(4);
    expect(steps[1]).toContain('Validate');
    expect(steps[2]).toContain('Commit and push');
    expect(steps[2]).toContain('nothing here commits or pushes');
    expect(steps[3]).toContain('Add application');
    expect(steps.join('\n')).not.toContain('kubectl');
  });
});
