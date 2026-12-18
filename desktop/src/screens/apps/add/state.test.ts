// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The draft's rules, pure (WI-1082, WI-1088): provenance decides what a read or a
// default may prefill, a generation decides whether an answer lands at all, the two
// read halves stay apart (a missing cue never erases a Git branch, a missing manifest
// never erases Git facts), and the review's arguments are the draft's only transport
// form, built at the press.
import { describe, expect, test } from 'bun:test';
import {
  type CheckoutRead,
  dnsNameProblem,
  type FieldDraft,
  type ManifestRead,
  reviewArgsOf,
} from './model';
import { type AddAppAction, type AddAppDraft, initialAddAppDraft, wizardReducer } from './state';

const blank: FieldDraft = { text: '', origin: 'untouched' };
const defaultOf = (text: string): FieldDraft => ({ text, origin: 'default' });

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

const GIT_OK: CheckoutRead = { kind: 'facts', facts: FACTS_A };
const GIT_OK_B: CheckoutRead = { kind: 'facts', facts: FACTS_B };
const GIT_NO_GIT: CheckoutRead = { kind: 'unavailable', why: 'no-git' };
const MANIFEST_NS: ManifestRead = {
  kind: 'facts',
  facts: { namespace: 'team-x', environments: ['staging', 'prod'] },
};

const answered = (
  generation: number,
  git: CheckoutRead = GIT_OK,
  manifest: ManifestRead = MANIFEST_NS,
  path = '/repo/a',
): AddAppAction => ({ type: 'inspectAnswer', path, generation, git, manifest });

const started = (generation: number, path = '/repo/a'): AddAppAction => ({
  type: 'inspectStart',
  path,
  generation,
});

const run = (state: AddAppDraft, ...actions: AddAppAction[]): AddAppDraft =>
  actions.reduce(wizardReducer, state);

describe('initial draft', () => {
  test('the remote branch with the CLI defaults standing, probe on, nothing read', () => {
    const draft = initialAddAppDraft();
    expect(draft.sourceKind).toBe('remote');
    expect(draft.step).toBe(0);
    expect(draft.project).toBe('apps');
    expect(draft.gate).toBe('present');
    expect(draft.gitProbe).toBe('probe');
    // The defaults are defaults — never observed facts, never secrets of the wizard.
    expect(draft.revision).toEqual(defaultOf('main'));
    expect(draft.sourcePath).toEqual(defaultOf(''));
    expect(draft.namespace).toEqual(defaultOf('apprafter'));
    expect(draft.repoUrl).toEqual(blank);
    expect(draft.logicalName).toEqual(blank);
    expect(draft.git).toEqual({ status: 'idle' });
    expect(draft.manifest).toEqual({ status: 'idle' });
    expect(draft.generation).toBe(0);
    expect(draft.localPath).toBe('');
    expect(draft.localRemote).toBe('');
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
      started(1),
      answered(1, { kind: 'facts', facts: { ...FACTS_A, name: 'checkout-app' } }),
    );
    expect(read.logicalName.text).toBe('my-app');
    expect(read.logicalName.origin).toBe('operator');
    // The namespace the manifest declared never takes a typed field either.
    const typed = run(after, { type: 'text', field: 'namespace', value: 'mine' }, started(1));
    const ns = run(typed, answered(1, GIT_OK, MANIFEST_NS));
    expect(ns.namespace).toEqual({ text: 'mine', origin: 'operator' });
  });

  test('an accepted read prefills the untouched fields, each half into its own fields', () => {
    const after = run(
      initialAddAppDraft(),
      { type: 'sourceKind', value: 'local', generation: 1 },
      started(2),
    );
    const done = run(after, answered(2));
    expect(done.repoUrl).toEqual({ text: FACTS_A.repoUrl, origin: 'observed' });
    expect(done.revision).toEqual({ text: FACTS_A.revision, origin: 'observed' });
    expect(done.sourcePath).toEqual({ text: FACTS_A.relativePath, origin: 'observed' });
    expect(done.logicalName).toEqual({ text: FACTS_A.name, origin: 'observed' });
    // The manifest half's namespace lands only in the namespace field.
    expect(done.namespace).toEqual({ text: 'team-x', origin: 'observed' });
    // Never prefilled by anything: the environment.
    expect(done.env).toEqual(blank);
    expect(done.git.status).toBe('facts');
    expect(done.manifest.status).toBe('read');
  });

  test('a missing cue never erases a Git branch; no git never erases a namespace', () => {
    // Git answered, cue could not run: the branch stands.
    const withGit = run(
      initialAddAppDraft(),
      { type: 'sourceKind', value: 'local', generation: 1 },
      started(2),
    );
    const gitOnly = run(withGit, answered(2, GIT_OK, { kind: 'unavailable', why: 'no-cue' }));
    expect(gitOnly.revision).toEqual({ text: FACTS_A.revision, origin: 'observed' });
    expect(gitOnly.repoUrl).toEqual({ text: FACTS_A.repoUrl, origin: 'observed' });
    expect(gitOnly.git.status).toBe('facts');
    expect(gitOnly.manifest).toEqual({
      status: 'read',
      path: '/repo/a',
      read: { kind: 'unavailable', why: 'no-cue' },
    });
    // Git could not run, the manifest answered: the namespace stands.
    const nsOnly = run(withGit, answered(2, GIT_NO_GIT, MANIFEST_NS));
    expect(nsOnly.namespace).toEqual({ text: 'team-x', origin: 'observed' });
    expect(nsOnly.revision).toEqual(blank);
    expect(nsOnly.git).toEqual({
      status: 'unavailable',
      path: '/repo/a',
      why: 'no-git',
      detail: null,
    });
  });

  test('an absent fact stays absent', () => {
    const after = run(
      initialAddAppDraft(),
      { type: 'sourceKind', value: 'local', generation: 1 },
      started(2),
      answered(
        2,
        {
          kind: 'facts',
          facts: { ...FACTS_A, repoUrl: null, name: null, revision: null, relativePath: null },
        },
        { kind: 'facts', facts: { namespace: null, environments: [] } },
      ),
    );
    expect(after.repoUrl.text).toBe('');
    expect(after.revision.text).toBe('');
    expect(after.sourcePath.text).toBe('');
    expect(after.logicalName.text).toBe('');
    expect(after.namespace.text).toBe('');
  });

  test('a newer read corrects an observed field, never a manual one', () => {
    const first = run(
      initialAddAppDraft(),
      { type: 'sourceKind', value: 'local', generation: 1 },
      started(2),
      answered(2, GIT_OK, MANIFEST_NS),
      { type: 'text', field: 'logicalName', value: 'my-app' },
      { type: 'localPath', value: '/repo/b', generation: 3 },
      started(4, '/repo/b'),
      answered(4, GIT_OK_B, MANIFEST_NS, '/repo/b'),
    );
    expect(first.repoUrl).toEqual({ text: FACTS_B.repoUrl, origin: 'observed' });
    expect(first.revision).toEqual({ text: FACTS_B.revision, origin: 'observed' });
    expect(first.sourcePath).toEqual({ text: FACTS_B.relativePath, origin: 'observed' });
    expect(first.logicalName).toEqual({ text: 'my-app', origin: 'operator' });
    expect(first.namespace).toEqual({ text: 'team-x', origin: 'observed' });
  });

  test('an answer with absent facts clears what the last checkout observed, never what was typed', () => {
    const afterA = run(
      initialAddAppDraft(),
      { type: 'sourceKind', value: 'local', generation: 1 },
      started(2),
      answered(2, GIT_OK, MANIFEST_NS),
      { type: 'text', field: 'repoUrl', value: 'https://manual.example.com/mine.git' },
      { type: 'localPath', value: '/repo/b', generation: 3 },
      started(4, '/repo/b'),
      answered(
        4,
        {
          kind: 'facts',
          facts: { ...FACTS_B, repoUrl: null, name: null, revision: null, relativePath: null },
        },
        { kind: 'missing' },
        '/repo/b',
      ),
    );
    expect(afterA.revision).toEqual(blank);
    expect(afterA.sourcePath).toEqual(blank);
    expect(afterA.logicalName).toEqual(blank);
    expect(afterA.namespace).toEqual(blank);
    expect(afterA.repoUrl).toEqual({
      text: 'https://manual.example.com/mine.git',
      origin: 'operator',
    });
  });

  test('a folder edit clears observed fields the moment it happens, keeps typed ones', () => {
    const afterA = run(
      initialAddAppDraft(),
      { type: 'sourceKind', value: 'local', generation: 1 },
      started(2),
      answered(2, GIT_OK, MANIFEST_NS),
      { type: 'text', field: 'revision', value: 'pinned' },
    );
    const edited = run(afterA, { type: 'localPath', value: '/repo/b', generation: 3 });
    expect(edited.repoUrl).toEqual(blank);
    expect(edited.sourcePath).toEqual(blank);
    expect(edited.namespace).toEqual(blank);
    expect(edited.revision).toEqual({ text: 'pinned', origin: 'operator' });
    expect(edited.git).toEqual({ status: 'idle' });
    expect(edited.manifest).toEqual({ status: 'idle' });
  });

  test('a remote edit retires the read the same way — the read is keyed by folder and remote', () => {
    const afterA = run(
      initialAddAppDraft(),
      { type: 'sourceKind', value: 'local', generation: 1 },
      started(2),
      answered(2, GIT_OK, MANIFEST_NS),
    );
    const edited = run(afterA, { type: 'localRemote', value: 'upstream', generation: 3 });
    expect(edited.localRemote).toBe('upstream');
    expect(edited.repoUrl).toEqual(blank);
    expect(edited.namespace).toEqual(blank);
    expect(edited.git).toEqual({ status: 'idle' });
    expect(edited.manifest).toEqual({ status: 'idle' });
  });
});

describe('the remote defaults and the source kind', () => {
  test('switching to local puts the defaults away; operator fields stand', () => {
    const typed = run(initialAddAppDraft(), {
      type: 'text',
      field: 'repoUrl',
      value: 'https://git.example.com/acme/app.git',
    });
    expect(typed.logicalName).toEqual(defaultOf('app'));
    const local = run(typed, { type: 'sourceKind', value: 'local', generation: 2 });
    expect(local.sourceKind).toBe('local');
    expect(local.revision).toEqual(blank);
    expect(local.namespace).toEqual(blank);
    expect(local.sourcePath).toEqual(blank);
    expect(local.logicalName).toEqual(blank);
    expect(local.repoUrl).toEqual({
      text: 'https://git.example.com/acme/app.git',
      origin: 'operator',
    });
  });

  test('coming back to remote restores the defaults, still never over typed fields', () => {
    const local = run(initialAddAppDraft(), { type: 'sourceKind', value: 'local', generation: 1 });
    const remote = run(local, { type: 'sourceKind', value: 'remote', generation: 2 });
    expect(remote.sourceKind).toBe('remote');
    expect(remote.revision).toEqual(defaultOf('main'));
    expect(remote.sourcePath).toEqual(defaultOf(''));
    expect(remote.namespace).toEqual(defaultOf('apprafter'));
    const typed = run(remote, { type: 'text', field: 'revision', value: 'v9' });
    const back = run(typed, { type: 'sourceKind', value: 'local', generation: 3 });
    expect(back.revision).toEqual({ text: 'v9', origin: 'operator' });
  });

  test('the typed URL suggests the logical name as a default; the operator’s word stands', () => {
    let draft = run(initialAddAppDraft(), {
      type: 'text',
      field: 'repoUrl',
      value: 'https://git.example.com/acme/Cool_App.git',
    });
    expect(draft.logicalName).toEqual(defaultOf('cool-app'));
    // A URL with no usable basename falls back the CLI's way; clearing withdraws it.
    draft = run(draft, { type: 'text', field: 'repoUrl', value: '///' });
    expect(draft.logicalName).toEqual(defaultOf('app'));
    draft = run(draft, { type: 'text', field: 'repoUrl', value: '' });
    expect(draft.logicalName).toEqual(blank);
    // The operator typed a name first: the URL never takes it back.
    draft = run(draft, { type: 'text', field: 'logicalName', value: 'mine' });
    draft = run(draft, { type: 'text', field: 'repoUrl', value: 'https://x/acme/other.git' });
    expect(draft.logicalName).toEqual({ text: 'mine', origin: 'operator' });
    // …and a typed name survives kind switches: only non-operator fields reset.
    expect(run(draft, { type: 'sourceKind', value: 'local', generation: 1 }).logicalName).toEqual({
      text: 'mine',
      origin: 'operator',
    });
    // The suggestion is the remote branch's only: an untouched local branch invents no name.
    const untouched = run(
      initialAddAppDraft(),
      { type: 'text', field: 'repoUrl', value: 'https://x/acme/other.git' },
      { type: 'sourceKind', value: 'local', generation: 1 },
    );
    expect(untouched.logicalName).toEqual(blank);
  });
});

describe('retirement', () => {
  test('an answer of a past generation lands nowhere', () => {
    const running = run(
      initialAddAppDraft(),
      { type: 'sourceKind', value: 'local', generation: 1 },
      started(2),
    );
    expect(running.git).toEqual({ status: 'running', path: '/repo/a' });
    expect(running.manifest).toEqual({ status: 'running', path: '/repo/a' });
    const edited = run(running, { type: 'localPath', value: '/repo/b', generation: 3 });
    const late = run(edited, answered(2));
    expect(late).toEqual(edited);
  });

  test('a switch of the source kind retires the in-flight read and puts both halves away', () => {
    const running = run(
      initialAddAppDraft(),
      { type: 'sourceKind', value: 'local', generation: 1 },
      started(2),
    );
    const remote = run(running, { type: 'sourceKind', value: 'remote', generation: 3 });
    expect(remote.git).toEqual({ status: 'idle' });
    expect(remote.manifest).toEqual({ status: 'idle' });
    expect(run(remote, answered(2))).toEqual(remote);
  });

  test('the whole read failing ends both halves and forgets what was observed', () => {
    const failed = run(
      initialAddAppDraft(),
      { type: 'sourceKind', value: 'local', generation: 1 },
      started(2),
      answered(2, GIT_OK, MANIFEST_NS),
      { type: 'localPath', value: '/repo/b', generation: 3 },
      started(4, '/repo/b'),
      { type: 'inspectFailed', path: '/repo/b', generation: 4 },
    );
    expect(failed.git).toEqual({
      status: 'unavailable',
      path: '/repo/b',
      why: 'unrunnable',
      detail: null,
    });
    expect(failed.manifest).toEqual({ status: 'idle' });
    expect(failed.repoUrl).toEqual(blank);
    expect(failed.revision).toEqual(blank);
    // A failed whole read is not re-shown as a manifest answer either: only a live
    // generation's own answer lands.
    expect(run(failed, answered(4, GIT_OK_B, MANIFEST_NS, '/repo/b')).git.status).toBe('facts');
  });
});

describe('steps and choices never touch the fields', () => {
  test('going, the project, the gate and the probe leave every field as it is', () => {
    const after = run(
      initialAddAppDraft(),
      { type: 'sourceKind', value: 'local', generation: 1 },
      started(2),
      answered(2, GIT_OK, MANIFEST_NS),
      { type: 'go', step: 1 },
      { type: 'project', value: 'platform' },
      { type: 'gate', value: 'confirmed' },
      { type: 'gitProbe', value: 'skip' },
    );
    expect(after.step).toBe(1);
    expect(after.project).toBe('platform');
    expect(after.gate).toBe('confirmed');
    expect(after.gitProbe).toBe('skip');
    expect(after.repoUrl.text).toBe(FACTS_A.repoUrl);
  });

  test('the custom AppProject card and its text are choices of their own (WI-1164)', () => {
    // The Custom card: arriving from a preset starts the field BLANK — never a preset
    // silently carried into a typed name — and the typed text IS the project.
    const afterCustom = run(initialAddAppDraft(), { type: 'projectCustom' });
    expect(afterCustom.projectCustom).toBe(true);
    expect(afterCustom.project).toBe('');
    const afterText = run(afterCustom, { type: 'projectText', value: 'team.checkout' });
    expect(afterText.project).toBe('team.checkout');
    expect(afterText.projectCustom).toBe(true);
    // A preset card replaces the custom choice whole.
    const afterPreset = run(afterText, { type: 'project', value: 'platform' });
    expect(afterPreset.project).toBe('platform');
    expect(afterPreset.projectCustom).toBe(false);
    // Re-entering Custom after a preset starts blank again; a preset click in between
    // replaced the custom word.
    expect(run(afterPreset, { type: 'projectCustom' }).project).toBe('');
  });
});

describe('the AppProject rides as a Kubernetes object name (WI-1164)', () => {
  const draft = (over: Partial<AddAppDraft> = {}): AddAppDraft => ({
    ...initialAddAppDraft(),
    repoUrl: { text: 'https://git.example.com/a.git', origin: 'operator' },
    revision: { text: 'main', origin: 'operator' },
    logicalName: { text: 'web', origin: 'operator' },
    namespace: { text: 'apprafter', origin: 'operator' },
    ...over,
  });

  test('a custom project rides trimmed; the presets are unaffected', () => {
    expect(reviewArgsOf(draft({ project: ' team.checkout ', projectCustom: true }))?.project).toBe(
      'team.checkout',
    );
    expect(reviewArgsOf(draft({ project: 'checkout-dev' }))?.project).toBe('checkout-dev');
    expect(reviewArgsOf(draft())?.project).toBe('apps');
  });

  test('a name Kubernetes could never have given an object holds the review form', () => {
    for (const bad of [
      'Team_Checkout',
      'Team_Checkout.io',
      'a..b',
      '.apps',
      'apps.',
      'a'.repeat(254),
    ]) {
      expect(reviewArgsOf(draft({ project: bad, projectCustom: true }))).toBeNull();
    }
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

  test('the defaults reach the review unchanged: root path, main, apprafter, probe on, remote selection null', () => {
    const args = reviewArgsOf(
      draft({
        repoUrl: { text: 'https://git.example.com/a.git', origin: 'operator' },
        logicalName: { text: 'web', origin: 'operator' },
      }),
    );
    expect(args).toEqual({
      repoUrl: 'https://git.example.com/a.git',
      revision: 'main',
      sourcePath: '',
      logicalName: 'web',
      namespace: 'apprafter',
      env: null,
      project: 'apps',
      gate: 'present',
      gitProbe: 'probe',
      sourceKind: 'remote',
      localPath: null,
      localRemote: null,
    });
  });

  test('a local selection rides exactly: mode, trimmed folder, named remote', () => {
    const args = reviewArgsOf(
      draft({
        sourceKind: 'local',
        localPath: ' /repo/a ',
        localRemote: ' upstream ',
        repoUrl: { text: 'https://git.example.com/a.git', origin: 'observed' },
        revision: { text: 'main', origin: 'observed' },
        logicalName: { text: 'web', origin: 'observed' },
        namespace: { text: 'apprafter', origin: 'operator' },
      }),
    );
    expect(args).toMatchObject({
      sourceKind: 'local',
      localPath: '/repo/a',
      localRemote: 'upstream',
    });
    // A local branch with no folder named carries no selection at all.
    const unselected = reviewArgsOf(
      draft({
        sourceKind: 'local',
        localPath: '   ',
        repoUrl: { text: 'https://git.example.com/a.git', origin: 'operator' },
        revision: { text: 'main', origin: 'default' },
        logicalName: { text: 'web', origin: 'default' },
        namespace: { text: 'apprafter', origin: 'default' },
      }),
    );
    expect(unselected).toMatchObject({ sourceKind: 'local', localPath: null, localRemote: null });
  });

  test('the remote branch never carries a local selection, whatever stray text remains', () => {
    const args = reviewArgsOf(
      draft({
        localPath: '/leftover',
        localRemote: 'upstream',
        repoUrl: { text: 'https://git.example.com/a.git', origin: 'operator' },
        revision: { text: 'main', origin: 'default' },
        logicalName: { text: 'web', origin: 'default' },
        namespace: { text: 'apprafter', origin: 'default' },
      }),
    );
    expect(args).toMatchObject({ sourceKind: 'remote', localPath: null, localRemote: null });
  });

  test('trimmed, a blank environment folded to null, the path as typed, the probe as chosen', () => {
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
        gitProbe: 'skip',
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
      gitProbe: 'skip',
      sourceKind: 'remote',
      localPath: null,
      localRemote: null,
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

describe('the declared environment is an explicit, re-validated choice (WI-1162)', () => {
  const LOCAL = run(initialAddAppDraft(), {
    type: 'sourceKind',
    value: 'local',
    generation: 1,
  });

  test('an untouched blank starts undecided, and no read or verdict promotes it', () => {
    expect(initialAddAppDraft().deployPick).toBe('undecided');
    const after = run(LOCAL, started(2), answered(2));
    expect(after.env).toEqual(blank);
    expect(after.deployPick).toBe('undecided');
    const missing = run(
      after,
      { type: 'localPath', value: '/repo/b', generation: 3 },
      started(4, '/repo/b'),
      answered(4, GIT_OK_B, { kind: 'missing' }, '/repo/b'),
    );
    expect(missing.env).toEqual(blank);
    expect(missing.deployPick).toBe('undecided');
  });

  test('a choice the fresh manifest does not declare retires undecided — never carried stale', () => {
    // Picked through the declared-environments picker…
    const picked = run(LOCAL, started(2), answered(2), { type: 'deploy', value: 'staging' });
    expect(picked.env).toEqual({ text: 'staging', origin: 'operator' });
    expect(picked.deployPick).toBe('env');
    // …or typed by hand: both are explicit env choices, both re-validated.
    const typed = run(LOCAL, started(2), answered(2), {
      type: 'text',
      field: 'env',
      value: 'staging',
    });
    expect(typed.deployPick).toBe('env');
    // A new read (a reinspection, another folder) whose manifest declares only prod:
    // the staging choice is stale, and retires to an undecided blank — never onto base.
    const prodOnly = {
      kind: 'facts',
      facts: { namespace: 'team-x', environments: ['prod'] },
    } as ManifestRead;
    for (const chosen of [picked, typed]) {
      const moved = run(
        chosen,
        { type: 'localPath', value: '/repo/b', generation: 3 },
        started(4, '/repo/b'),
        answered(4, GIT_OK_B, prodOnly, '/repo/b'),
      );
      expect(moved.env).toEqual(blank);
      expect(moved.deployPick).toBe('undecided');
    }
  });

  test('a still-declared choice and a deliberate base stand a fresh answer', () => {
    const chosen = run(LOCAL, started(2), answered(2), { type: 'deploy', value: 'staging' });
    expect(run(chosen, started(3), answered(3)).env).toEqual({
      text: 'staging',
      origin: 'operator',
    });
    // Base is the picker's own null: a deliberate, standing choice — under a declared
    // set and under a base-only manifest alike.
    const base = run(LOCAL, started(2), answered(2), { type: 'deploy', value: null });
    expect(base.env).toEqual({ text: '', origin: 'operator' });
    expect(base.deployPick).toBe('base');
    expect(run(base, started(3), answered(3)).deployPick).toBe('base');
    expect(
      run(
        base,
        started(3),
        answered(3, GIT_OK, { kind: 'facts', facts: { namespace: null, environments: [] } }),
      ).deployPick,
    ).toBe('base');
  });

  test('deleting the environment text is no choice at all — never a silent base', () => {
    const picked = run(LOCAL, started(2), answered(2), { type: 'deploy', value: 'staging' });
    const cleared = run(picked, { type: 'text', field: 'env', value: '' });
    expect(cleared.env).toEqual(blank);
    expect(cleared.deployPick).toBe('undecided');
    // Even after a deliberate base, clearing the text retires the whole decision.
    const base = run(LOCAL, started(2), answered(2), { type: 'deploy', value: null });
    const clearedBase = run(base, { type: 'text', field: 'env', value: ' ' });
    expect(clearedBase.env).toEqual(blank);
    expect(clearedBase.deployPick).toBe('undecided');
    // And a typed word is an explicit env choice on its own.
    const typed = run(cleared, { type: 'text', field: 'env', value: 'dev' });
    expect(typed.deployPick).toBe('env');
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
