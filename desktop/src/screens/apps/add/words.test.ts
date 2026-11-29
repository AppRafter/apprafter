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
      notice: { notice: 'no_matching_creds', repo: 'git.example/acme/web' },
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
  test('the created toast says registered, and the notice is no coverage claim', () => {
    expect(appliedToastMessage({ applied: 'created', name: 'web', notice: null }, 'apps')).toBe(
      'Registered web.',
    );
    // A project other than apps names itself and the list that will not show it.
    const elsewhere = appliedToastMessage(
      { applied: 'created', name: 'web', notice: null },
      'platform-providers',
    );
    expect(elsewhere).toContain('in AppProject platform-providers');
    expect(elsewhere).toContain("only AppProject 'apps'");
    expect(elsewhere).toContain('will not appear there');
    const withNotice = appliedToastMessage(
      {
        applied: 'created',
        name: 'web',
        notice: { notice: 'no_matching_creds', repo: 'git.example/acme/web' },
      },
      'apps',
    );
    expect(withNotice).toContain('Registered web.');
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
