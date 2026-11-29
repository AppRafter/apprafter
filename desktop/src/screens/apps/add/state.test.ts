// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The draft's rules, pure (WI-1082): provenance decides what a read may prefill, a
// generation decides whether an answer lands at all, and the review's arguments are the
// draft's only transport form, built at the press.
import { describe, expect, test } from 'bun:test';
import { type CheckoutFacts, dnsNameProblem, type FieldDraft, reviewArgsOf } from './model';
import { type AddAppAction, type AddAppDraft, initialAddAppDraft, wizardReducer } from './state';

const blank: FieldDraft = { text: '', origin: 'untouched' };

const FACTS_A = {
  repoUrl: 'https://git.example.com/acme/a.git',
  name: 'a',
  revision: 'main',
  detachedHead: false,
  relativePath: 'svc/a',
};

const FACTS_B = {
  repoUrl: 'https://git.example.com/acme/b.git',
  name: 'b',
  revision: 'v2',
  detachedHead: false,
  relativePath: 'svc/b',
};

const facts = (
  generation: number,
  factsOf: CheckoutFacts = FACTS_A,
  path = '/repo/a',
): AddAppAction => ({
  type: 'inspectFacts',
  path,
  generation,
  facts: factsOf,
});

const run = (state: AddAppDraft, ...actions: AddAppAction[]): AddAppDraft =>
  actions.reduce(wizardReducer, state);

describe('initial draft', () => {
  test('explicit remote source, everything empty, generation 0', () => {
    const draft = initialAddAppDraft();
    expect(draft.sourceKind).toBe('remote');
    expect(draft.step).toBe(0);
    expect(draft.project).toBe('apps');
    expect(draft.gate).toBe('present');
    expect(draft.repoUrl).toEqual({ text: '', origin: 'untouched' });
    expect(draft.inspection).toEqual({ status: 'idle' });
    expect(draft.generation).toBe(0);
  });
});

describe('provenance', () => {
  test('an edit is the operator’s, and no fact may overwrite it', () => {
    const after = run(initialAddAppDraft(), {
      type: 'text',
      field: 'logicalName',
      value: 'my-app',
    });
    expect(after.logicalName).toEqual({ text: 'my-app', origin: 'operator' });
    const read = run(
      after,
      { type: 'inspectStart', path: '/repo/a', generation: 1 },
      facts(1, { ...FACTS_A, name: 'checkout-app' }),
    );
    expect(read.logicalName.text).toBe('my-app');
    expect(read.logicalName.origin).toBe('operator');
  });

  test('an accepted read prefills only the untouched fields, each marked observed', () => {
    const after = run(
      initialAddAppDraft(),
      { type: 'inspectStart', path: '/repo/a', generation: 1 },
      facts(1),
    );
    expect(after.repoUrl).toEqual({ text: FACTS_A.repoUrl, origin: 'observed' });
    expect(after.revision).toEqual({ text: 'main', origin: 'observed' });
    // The checkout's path in its repository is the source directory's observed fact.
    expect(after.sourcePath).toEqual({ text: 'svc/a', origin: 'observed' });
    expect(after.logicalName).toEqual({ text: 'a', origin: 'observed' });
    // Never observed, never prefilled: the namespace and the environment.
    expect(after.namespace).toEqual({ text: '', origin: 'untouched' });
    expect(after.env).toEqual({ text: '', origin: 'untouched' });
    expect(after.inspection.status).toBe('facts');
  });

  test('an absent fact stays absent', () => {
    const after = run(
      initialAddAppDraft(),
      { type: 'inspectStart', path: '/repo/a', generation: 1 },
      facts(1, { ...FACTS_A, repoUrl: null, name: null, revision: null, relativePath: null }),
    );
    expect(after.repoUrl.text).toBe('');
    expect(after.revision.text).toBe('');
    expect(after.sourcePath.text).toBe('');
    expect(after.logicalName.text).toBe('');
  });

  test('a newer read corrects an observed field, never a manual one', () => {
    const first = run(
      initialAddAppDraft(),
      { type: 'inspectStart', path: '/repo/a', generation: 1 },
      facts(1),
      { type: 'text', field: 'logicalName', value: 'my-app' },
      { type: 'localPath', value: '/repo/b', generation: 2 },
      { type: 'inspectStart', path: '/repo/b', generation: 3 },
      facts(3, FACTS_B, '/repo/b'),
    );
    expect(first.repoUrl).toEqual({ text: FACTS_B.repoUrl, origin: 'observed' });
    expect(first.revision).toEqual({ text: 'v2', origin: 'observed' });
    expect(first.sourcePath).toEqual({ text: 'svc/b', origin: 'observed' });
    expect(first.logicalName).toEqual({ text: 'my-app', origin: 'operator' });
  });

  test('an answer with absent facts clears what the last checkout observed, never what was typed', () => {
    // Checkout A answered fully; the operator typed the URL by hand on top of it.
    const afterA = run(
      initialAddAppDraft(),
      { type: 'inspectStart', path: '/repo/a', generation: 1 },
      facts(1),
      { type: 'text', field: 'repoUrl', value: 'https://manual.example.com/mine.git' },
      // Checkout B has no origin and a detached HEAD: the facts are absent.
      { type: 'localPath', value: '/repo/b', generation: 2 },
      { type: 'inspectStart', path: '/repo/b', generation: 3 },
      facts(
        3,
        { ...FACTS_B, repoUrl: null, name: null, revision: null, relativePath: null },
        '/repo/b',
      ),
    );
    // B's blanks are blanks — A's observed URL and revision never survive as defaults.
    expect(afterA.revision).toEqual(blank);
    expect(afterA.sourcePath).toEqual(blank);
    expect(afterA.logicalName).toEqual(blank);
    // What the operator typed stands.
    expect(afterA.repoUrl).toEqual({
      text: 'https://manual.example.com/mine.git',
      origin: 'operator',
    });
  });

  test('a folder edit clears observed fields the moment it happens, keeps typed ones', () => {
    const afterA = run(
      initialAddAppDraft(),
      { type: 'inspectStart', path: '/repo/a', generation: 1 },
      facts(1),
      { type: 'text', field: 'revision', value: 'pinned' },
    );
    const edited = run(afterA, { type: 'localPath', value: '/repo/b', generation: 2 });
    expect(edited.repoUrl).toEqual(blank);
    expect(edited.sourcePath).toEqual(blank);
    expect(edited.revision).toEqual({ text: 'pinned', origin: 'operator' });
  });

  test('a source-kind switch clears observed fields as well', () => {
    const afterA = run(
      initialAddAppDraft(),
      { type: 'inspectStart', path: '/repo/a', generation: 1 },
      facts(1),
    );
    const remote = run(afterA, { type: 'sourceKind', value: 'remote', generation: 2 });
    expect(remote.repoUrl).toEqual(blank);
    expect(remote.revision).toEqual(blank);
    expect(remote.sourcePath).toEqual(blank);
  });

  test('an unavailable read clears observed fields too', () => {
    const afterA = run(
      initialAddAppDraft(),
      { type: 'inspectStart', path: '/repo/a', generation: 1 },
      facts(1),
      { type: 'localPath', value: '/repo/b', generation: 2 },
      { type: 'inspectStart', path: '/repo/b', generation: 3 },
    );
    const failed = run(afterA, {
      type: 'inspectUnavailable',
      path: '/repo/b',
      generation: 3,
      why: 'unrunnable',
      detail: null,
    });
    expect(failed.repoUrl).toEqual(blank);
    expect(failed.revision).toEqual(blank);
    expect(failed.inspection.status).toBe('unavailable');
  });
});

describe('retirement', () => {
  test('an answer of a past generation lands nowhere', () => {
    const started = run(initialAddAppDraft(), {
      type: 'inspectStart',
      path: '/repo/a',
      generation: 1,
    });
    expect(started.inspection).toEqual({ status: 'running', path: '/repo/a' });
    // The operator edited the checkout path: the read of the old one is retired.
    const edited = run(started, { type: 'localPath', value: '/repo/b', generation: 2 });
    const late = run(edited, facts(1));
    expect(late).toEqual(edited);
  });

  test('a switch of the source kind retires the in-flight read and puts the read away', () => {
    const started = run(initialAddAppDraft(), {
      type: 'inspectStart',
      path: '/repo/a',
      generation: 1,
    });
    const remote = run(started, { type: 'sourceKind', value: 'remote', generation: 2 });
    expect(remote.inspection).toEqual({ status: 'idle' });
    expect(run(remote, facts(1))).toEqual(remote);
    // …and arriving back on local starts clean, not with the old read.
    const back = run(remote, { type: 'sourceKind', value: 'local', generation: 3 });
    expect(back.inspection).toEqual({ status: 'idle' });
  });

  test('an unavailable read lands only at its own generation', () => {
    const started = run(initialAddAppDraft(), {
      type: 'inspectStart',
      path: '/repo/a',
      generation: 7,
    });
    const failed = run(started, {
      type: 'inspectUnavailable',
      path: '/repo/a',
      generation: 7,
      why: 'no-git',
      detail: null,
    });
    expect(failed.inspection).toEqual({
      status: 'unavailable',
      path: '/repo/a',
      why: 'no-git',
      detail: null,
    });
    const edited = run(failed, { type: 'localPath', value: '/repo/b', generation: 8 });
    expect(edited.inspection).toEqual({ status: 'idle' });
  });
});

describe('steps and choices never touch the fields', () => {
  test('going, the project and the gate leave every field as it is', () => {
    const after = run(
      initialAddAppDraft(),
      { type: 'inspectStart', path: '/repo/a', generation: 1 },
      facts(1),
      { type: 'go', step: 1 },
      { type: 'project', value: 'platform' },
      { type: 'gate', value: 'confirmed' },
    );
    expect(after.step).toBe(1);
    expect(after.project).toBe('platform');
    expect(after.gate).toBe('confirmed');
    expect(after.repoUrl.text).toBe(FACTS_A.repoUrl);
  });
});

describe('reviewArgsOf — the draft’s one transport form', () => {
  const draft = (over: Partial<AddAppDraft> = {}): AddAppDraft => ({
    ...initialAddAppDraft(),
    ...over,
  });

  test('null while a required field is missing or wrong', () => {
    expect(reviewArgsOf(draft())).toBeNull();
    // A source without its destination names is not a registration yet.
    expect(
      reviewArgsOf(
        draft({
          repoUrl: { text: 'https://git.example.com/a.git', origin: 'operator' },
          revision: { text: 'main', origin: 'operator' },
        }),
      ),
    ).toBeNull();
    // An invalid logical name (uppercase, a space) blocks too.
    expect(
      reviewArgsOf(
        draft({
          repoUrl: { text: 'https://git.example.com/a.git', origin: 'operator' },
          revision: { text: 'main', origin: 'operator' },
          logicalName: { text: 'My App', origin: 'operator' },
          namespace: { text: 'apprafter', origin: 'operator' },
        }),
      ),
    ).toBeNull();
  });

  test('trimmed, a blank environment folded to null, the path as typed', () => {
    const args = reviewArgsOf(
      draft({
        repoUrl: { text: ' https://git.example.com/a.git ', origin: 'operator' },
        revision: { text: ' main ', origin: 'observed' },
        sourcePath: { text: ' /svc/web ', origin: 'observed' },
        logicalName: { text: 'web', origin: 'operator' },
        namespace: { text: ' apprafter ', origin: 'operator' },
        env: { text: '   ', origin: 'operator' },
        project: 'platform',
        gate: 'confirmed',
      }),
    );
    expect(args).toEqual({
      repoUrl: 'https://git.example.com/a.git',
      revision: 'main',
      sourcePath: '/svc/web',
      logicalName: 'web',
      namespace: 'apprafter',
      env: null,
      project: 'platform',
      gate: 'confirmed',
    });
  });

  test('a typed environment rides as it is (trimmed)', () => {
    const args = reviewArgsOf(
      draft({
        repoUrl: { text: 'https://git.example.com/a.git', origin: 'operator' },
        revision: { text: 'main', origin: 'operator' },
        logicalName: { text: 'web', origin: 'operator' },
        namespace: { text: 'apprafter', origin: 'operator' },
        env: { text: ' staging ', origin: 'operator' },
      }),
    );
    expect(args?.env).toBe('staging');
  });
});

describe('dnsNameProblem — the one k8s label rule for both names', () => {
  test('empty, length, characters, edge dashes', () => {
    expect(dnsNameProblem('')).toBe('empty');
    expect(dnsNameProblem('web-app')).toBeNull();
    expect(dnsNameProblem('My-App')).toBe('invalid_char');
    expect(dnsNameProblem('-web-')).toBe('edge_dash');
    expect(dnsNameProblem('web_app')).toBe('invalid_char');
    expect(dnsNameProblem('a'.repeat(64))).toBe('too_long');
    expect(dnsNameProblem('a'.repeat(63))).toBeNull();
  });
});
