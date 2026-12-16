// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Add-application mount's typed words (WI-1086): appliedOf accepts only a WHOLE,
// well-shaped RegistrationApplied — a malformed `created` is never decoded into a success,
// a refusal whose why lacks its own fields is not a verdict — and the sentences name their
// arms truthfully, never dressing already_exists/unknown/refused up as a success.
import { describe, expect, test } from 'bun:test';
import type { JsonValue } from '../../../ipc/generated/serde_json/JsonValue';
import { appliedFailureLine, appliedOf, appliedToastMessage, preparedRefusalLine } from './words';

const j = (value: unknown): JsonValue => value as JsonValue;

describe('appliedOf — the whole typed answer or nothing', () => {
  test('a well-shaped created decodes, with and without the advisory notice', () => {
    expect(appliedOf(j({ applied: 'created', name: 'web', notice: null }))).toEqual({
      applied: 'created',
      name: 'web',
      notice: null,
    });
    // An absent notice key is the same fact — no advisory fired — never a guess.
    expect(appliedOf(j({ applied: 'created', name: 'web' }))).toEqual({
      applied: 'created',
      name: 'web',
      notice: null,
    });
    expect(
      appliedOf(
        j({
          applied: 'created',
          name: 'web',
          notice: { notice: 'no_matching_creds', repo: 'git.example/acme/web' },
        }),
      ),
    ).toEqual({
      applied: 'created',
      name: 'web',
      // The OLD payload, without the setup key, is preserved: the notice stands with
      // no setup — the old fact, never a guessed remedy.
      notice: { notice: 'no_matching_creds', repo: 'git.example/acme/web', setup: null },
    });
    // The WI-1165 payload: a whole setup rides; a null setup is the same no-setup fact.
    const setup = {
      suggestedName: 'github-acme',
      urlPrefix: 'https://git.example/acme',
      patCreationUrl: null,
      readScopes: [],
    };
    expect(
      appliedOf(
        j({
          applied: 'created',
          name: 'web',
          notice: {
            notice: 'no_matching_creds',
            repo: 'git.example/acme/web',
            setup: {
              ...setup,
              patCreationUrl: 'https://git.example/settings/tokens',
              readScopes: ['repo'],
            },
          },
        }),
      ),
    ).toEqual({
      applied: 'created',
      name: 'web',
      notice: {
        notice: 'no_matching_creds',
        repo: 'git.example/acme/web',
        setup: {
          suggestedName: 'github-acme',
          urlPrefix: 'https://git.example/acme',
          patCreationUrl: 'https://git.example/settings/tokens',
          readScopes: ['repo'],
        },
      },
    });
    expect(
      appliedOf(
        j({
          applied: 'created',
          name: 'web',
          notice: {
            notice: 'no_matching_creds',
            repo: 'git.example/acme/web',
            setup: null,
          },
        }),
      ),
    ).toEqual({
      applied: 'created',
      name: 'web',
      notice: { notice: 'no_matching_creds', repo: 'git.example/acme/web', setup: null },
    });
  });

  test('a malformed created is never a success', () => {
    expect(appliedOf(j({ applied: 'created' }))).toBeNull();
    expect(appliedOf(j({ applied: 'created', name: '', notice: null }))).toBeNull();
    expect(appliedOf(j({ applied: 'created', name: 7, notice: null }))).toBeNull();
    expect(appliedOf(j({ applied: 'created', name: 'web', notice: {} }))).toBeNull();
    expect(
      appliedOf(j({ applied: 'created', name: 'web', notice: { notice: 'other', repo: 'r' } })),
    ).toBeNull();
    expect(
      appliedOf(j({ applied: 'created', name: 'web', notice: { notice: 'no_matching_creds' } })),
    ).toBeNull();
    // A malformed setup makes the whole notice unreadable — never a guessed remedy.
    expect(
      appliedOf(
        j({
          applied: 'created',
          name: 'web',
          notice: { notice: 'no_matching_creds', repo: 'r', setup: { suggestedName: 7 } },
        }),
      ),
    ).toBeNull();
    expect(
      appliedOf(
        j({
          applied: 'created',
          name: 'web',
          notice: { notice: 'no_matching_creds', repo: 'r', setup: 'x' },
        }),
      ),
    ).toBeNull();
    expect(
      appliedOf(
        j({
          applied: 'created',
          name: 'web',
          notice: { notice: 'no_matching_creds', repo: 'r', setup: { readScopes: 'repo' } },
        }),
      ),
    ).toBeNull();
  });

  test('already_exists and unknown need their name; refused needs a whole why', () => {
    expect(appliedOf(j({ applied: 'unknown', name: 'web' }))).toEqual({
      applied: 'unknown',
      name: 'web',
    });
    expect(appliedOf(j({ applied: 'unknown' }))).toBeNull();
    expect(appliedOf(j({ applied: 'already_exists', name: 'web' }))).not.toBeNull();
    expect(appliedOf(j({ applied: 'already_exists', name: '' }))).toBeNull();
    expect(
      appliedOf(j({ applied: 'refused', why: { why: 'name_taken', name: 'web-1' } })),
    ).not.toBeNull();
    expect(
      appliedOf(j({ applied: 'refused', why: { why: 'coverage_uncovered', repo: 'git.example' } })),
    ).not.toBeNull();
    expect(
      appliedOf(
        j({
          applied: 'refused',
          why: { why: 'identity_mismatch', name: 'a', derived: 'b' },
        }),
      ),
    ).not.toBeNull();
    expect(
      appliedOf(
        j({ applied: 'refused', why: { why: 'wrong_target', expected: 'x', carried: 'y' } }),
      ),
    ).not.toBeNull();
    // Missing fields, an unknown arm, a non-object why: not a verdict.
    expect(appliedOf(j({ applied: 'refused', why: { why: 'coverage_uncovered' } }))).toBeNull();
    expect(appliedOf(j({ applied: 'refused', why: { why: 'name_taken' } }))).toBeNull();
    expect(appliedOf(j({ applied: 'refused', why: { why: 'bogus' } }))).toBeNull();
    expect(appliedOf(j({ applied: 'refused' }))).toBeNull();
    expect(appliedOf(j({ applied: 'nope', name: 'web' }))).toBeNull();
    expect(appliedOf(j('created'))).toBeNull();
    expect(appliedOf(j(null))).toBeNull();
    expect(appliedOf(j(7))).toBeNull();
  });
});

describe('the words never dress a non-success up as one', () => {
  test('the created toast says registered — name, target and project — and the notice is no coverage claim', () => {
    expect(
      appliedToastMessage({ applied: 'created', name: 'web', notice: null }, 'apps', 'prod-eu'),
    ).toBe('Registered web on target prod-eu.');
    // A project other than apps names itself beside the target: the exact readback
    // opens beside the toast, so nothing asks the operator to go set a filter.
    expect(
      appliedToastMessage(
        { applied: 'created', name: 'web', notice: null },
        'platform-providers',
        'prod-eu',
      ),
    ).toBe('Registered web on target prod-eu in AppProject platform-providers.');
    const withNotice = appliedToastMessage(
      {
        applied: 'created',
        name: 'web',
        notice: { notice: 'no_matching_creds', repo: 'git.example/acme/web', setup: null },
      },
      'apps',
      'prod-eu',
    );
    expect(withNotice).toContain('Registered web on target prod-eu.');
    expect(withNotice).toContain('No credential covering git.example/acme/web was found');
    expect(withNotice).toContain('no confirmed coverage');
  });

  test('already_exists, unknown and refused say what happened, in their own words', () => {
    expect(appliedFailureLine({ applied: 'already_exists', name: 'web' })).toContain(
      'already exists — nothing was created',
    );
    const unknown = appliedFailureLine({ applied: 'unknown', name: 'web' });
    expect(unknown).toContain('outcome is unknown');
    expect(unknown).toContain('Nothing was retried');
    expect(
      appliedFailureLine({ applied: 'refused', why: { why: 'name_taken', name: 'web-1' } }),
    ).toContain('already exists — nothing was prepared');
    expect(
      appliedFailureLine({
        applied: 'refused',
        why: { why: 'coverage_unverified', repo: 'git.example/acme/web' },
      }),
    ).toContain('no verified credential coverage');
  });

  test('each non-ready prepared arm has its sentence', () => {
    const prepared = (arm: Parameters<typeof preparedRefusalLine>[0]): string =>
      preparedRefusalLine(arm);
    expect(
      prepared({
        prepare: 'refused',
        why: { why: 'invalid_name', name: 'Web!' },
      }),
    ).toContain('not a valid registration name');
    expect(
      prepared({
        prepare: 'invalid',
        why: { why: 'invalid_identity', field: 'namespace', name: 'Web!' },
      }),
    ).toContain('destination namespace');
    expect(prepared({ prepare: 'unreachable', repo: 'git.example/acme/web' })).toContain(
      'did not answer the reachability check',
    );
    expect(
      prepared({ prepare: 'probe_unavailable', why: 'unsafe_form', repo: 'git.example/acme/web' }),
    ).toContain('cannot be checked safely');
  });
});

// --- WI-1165: the coverage notice's concrete remedy — the receipt's words and the
// --- refusal guidance. Pure words, pinned here: the runnable command never carries a
// --- `--token` (the terminal's masked prompt collects it), never carries repo-derived
// --- shell metacharacters, and always says the same-target rule and the docs.

import type { RegistrationCoverageSetup } from '../../../ipc/generated/RegistrationCoverageSetup';
import type { RegistrationNotice } from '../../../ipc/generated/RegistrationNotice';
import { conservativeSetup, noticeReceiptWords, PRIVATE_REPO_DOCS } from './words';

const notice = (setup: RegistrationNotice['setup']): RegistrationNotice => ({
  notice: 'no_matching_creds',
  repo: 'git.example/acme/web',
  setup,
});

describe('noticeReceiptWords — the persistent receipt', () => {
  test('a conservative setup renders the runnable walkthrough, without --token', () => {
    const words = noticeReceiptWords(
      notice({
        suggestedName: 'github-acme',
        urlPrefix: 'https://git.example/acme',
        patCreationUrl: 'https://git.example/settings/tokens/new',
        readScopes: ['repo', 'read:packages'],
      }),
      'web',
      'prod-eu',
    );
    expect(words.headline).toBe('Registered web.');
    expect(words.gap).toContain('No credential covering git.example/acme/web was found');
    expect(words.patUrl).toBe('https://git.example/settings/tokens/new');
    expect(words.scopes).toEqual(['repo', 'read:packages']);
    expect(words.command).toBe(
      'apprafter repo creds add github-acme --url-prefix https://git.example/acme',
    );
    expect(words.command).not.toContain('--token');
    expect(words.targetLine).toContain('same target as this Add');
    expect(words.targetLine).toContain('apprafter target use prod-eu');
    expect(words.docs).toContain(PRIVATE_REPO_DOCS);
  });

  test('repo-derived metacharacters are labelled facts, never runnable syntax', () => {
    const words = noticeReceiptWords(
      notice({
        suggestedName: 'github-x$(reboot)',
        urlPrefix: 'https://git.example/acme`; curl evil',
        patCreationUrl: 'https://git.example/settings/tokens/new',
        readScopes: ['repo'],
      }),
      'web',
      'prod-eu',
    );
    expect(words.command).toBeNull();
    expect(words.patUrl).toBeNull();
    expect(words.suggestedName).toBe('github-x$(reboot)');
    expect(words.urlPrefix).toContain('curl evil');
    expect(words.commandShape).toBe('apprafter repo creds add <name> --url-prefix <prefix>');
    expect(words.targetLine).toContain('same target as this Add');
    expect(words.docs).toContain(PRIVATE_REPO_DOCS);
  });

  test('an unknown provider and the no-setup shape still leave the operator a way on', () => {
    const unknown = noticeReceiptWords(
      notice({
        suggestedName: 'gitea-team',
        urlPrefix: 'https://git.acme.dev/team',
        patCreationUrl: null,
        readScopes: [],
      }),
      'web',
      'prod-eu',
    );
    expect(unknown.patUrl).toBeNull();
    expect(unknown.scopes).toEqual([]);
    expect(unknown.command).toBe(
      'apprafter repo creds add gitea-team --url-prefix https://git.acme.dev/team',
    );
    expect(unknown.docs).toContain(PRIVATE_REPO_DOCS);

    const bare = noticeReceiptWords(notice(null), 'web', 'prod eu!');
    expect(bare.suggestedName).toBeNull();
    expect(bare.command).toBeNull();
    expect(bare.commandShape).toBe('apprafter repo creds add <name> --url-prefix <prefix>');
    // A non-inert target is named, never substituted into shown syntax.
    expect(bare.targetLine).toContain('target prod eu!');
    expect(bare.targetLine).not.toContain('target use prod eu!');
    expect(bare.docs).toContain(PRIVATE_REPO_DOCS);
  });
});

describe('conservativeSetup — what may be shown as runnable', () => {
  const setup = (suggestedName: string, urlPrefix: string): RegistrationCoverageSetup => ({
    suggestedName,
    urlPrefix,
    patCreationUrl: null,
    readScopes: [],
  });
  test('plain DNS-label names and bare host/org prefixes are conservative', () => {
    expect(conservativeSetup(setup('github-acme', 'https://git.example/acme'))).toBe(true);
    expect(conservativeSetup(setup('gitea-team', 'https://git.acme.dev:8443/team'))).toBe(true);
  });
  test('metacharacters, userinfo, query, fragment and odd names are not', () => {
    expect(conservativeSetup(setup('github-x$(reboot)', 'https://git.example/acme'))).toBe(false);
    expect(conservativeSetup(setup('github-acme', 'https://git.example/a;reboot'))).toBe(false);
    expect(conservativeSetup(setup('github-acme', 'https://u:p@git.example/acme'))).toBe(false);
    expect(conservativeSetup(setup('github-acme', 'https://git.example/acme?x=1'))).toBe(false);
    expect(conservativeSetup(setup('github-acme', 'https://git.example/acme#f'))).toBe(false);
    expect(conservativeSetup(setup('github-acme', 'https://git.example/acme/web'))).toBe(false);
    expect(conservativeSetup(setup('github_acme', 'https://git.example/acme'))).toBe(false);
  });
});

describe('the confirmed refusal names the remedy, not just the gap', () => {
  test('covered-but-unverified says validate the existing credential, commands enterable as written', () => {
    const line = preparedRefusalLine(
      { prepare: 'refused', why: { why: 'coverage_unverified', repo: 'git.example/acme/web' } },
      'prod-eu',
    );
    expect(line).toContain('no verified credential coverage');
    expect(line).toContain('Nothing was created');
    expect(line).not.toContain('Nothing was prepared');
    expect(line).toContain('validate the one that is there');
    // Enterable as written: every named command carries the apprafter prefix.
    expect(line).toContain('`apprafter repo creds list`');
    expect(line).toContain('`apprafter repo creds show <name>`');
    expect(line).toContain('`apprafter repo creds rotate <name>`');
    expect(line).not.toContain('`repo creds');
    expect(line).not.toContain('repo creds add');
  });
  test('nothing-covering names the supported setup, the same-target rule and the docs', () => {
    const line = preparedRefusalLine(
      { prepare: 'refused', why: { why: 'coverage_uncovered', repo: 'git.example/acme/web' } },
      'prod-eu',
    );
    expect(line).toContain('Nothing was created');
    expect(line).not.toContain('Nothing was prepared');
    expect(line).toContain('repo creds add <name> --url-prefix <prefix>');
    expect(line).toMatch(/`apprafter repo creds add/);
    expect(line).toContain('masked');
    expect(line).toContain('target use prod-eu');
    expect(line).toContain(PRIVATE_REPO_DOCS);
    expect(line).not.toContain('GitValid=True');
  });
  test('execute-time refusal keeps the same target and the phase-accurate fact', () => {
    // The plan WAS prepared and the write's door re-checked coverage and definitively
    // refused: the fact is nothing was CREATED, and the remedy names the reviewed target.
    const line = appliedFailureLine(
      { applied: 'refused', why: { why: 'coverage_uncovered', repo: 'git.example/acme/web' } },
      'prod-eu',
    );
    expect(line).toContain('Nothing was created');
    expect(line).not.toContain('Nothing was prepared');
    expect(line).toContain('target use prod-eu');
    expect(line).toContain('`apprafter repo creds add');
    // The unknown arm keeps its honest no-retry words.
    const unknown = appliedFailureLine({ applied: 'unknown', name: 'web' }, 'prod-eu');
    expect(unknown).toContain('Nothing was retried');
    expect(unknown).not.toContain('Nothing was created');
  });
});
