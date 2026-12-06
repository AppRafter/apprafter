// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Add-application wizard's component facts (WI-1082, wired in WI-1088): the remote
// path reviews exactly the edited arguments — CLI defaults standing, clearly said to be
// defaults, the Git-check choice riding along, no repository ever contacted — and the
// local path runs the REAL client adapter over realistic partial wire answers: the Git
// half and the manifest half land together and stand apart, the retired ask's native
// read is cancelled through the owner's id, a late answer lands nowhere, and the
// scaffold invitation exists only on a genuinely missing manifest and only through the
// owner's supplied callback. No fake production inspect or write callback anywhere.
import { afterEach, describe, expect, mock, test } from 'bun:test';
import { act, cleanup, render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { StrictMode } from 'react';
import type { AddHints } from '../../../ipc/generated/AddHints';
import type { AddSourceRead } from '../../../ipc/generated/AddSourceRead';
import type { DefaultEnvironmentHint } from '../../../ipc/generated/DefaultEnvironmentHint';
import type { NamespaceHint } from '../../../ipc/generated/NamespaceHint';
import { AddAppWizard } from './AddAppWizard';
import { sourceInspectOf } from './adapter';
import type {
  CheckoutFacts,
  CheckoutRead,
  GenerateEntry,
  ManifestRead,
  SourceInspect,
  SourceInspectAsk,
  SourceRead,
} from './model';

const FACTS_A = {
  repoUrl: 'https://git.example.com/acme/a.git',
  name: 'a-app',
  revision: 'develop',
  detachedHead: false,
  relativePath: 'svc/a',
} satisfies CheckoutFacts;

const FACTS_B = {
  repoUrl: 'https://git.example.com/acme/b.git',
  name: 'b-app',
  revision: 'v2',
  detachedHead: false,
  relativePath: 'svc/b',
} satisfies CheckoutFacts;

const GIT_OK_A: CheckoutRead = { kind: 'facts', facts: FACTS_A };
const GIT_NO_GIT: CheckoutRead = { kind: 'unavailable', why: 'no-git' };
const MANIFEST_NO_CUE: ManifestRead = { kind: 'unavailable', why: 'no-cue' };
const MANIFEST_NS: ManifestRead = {
  kind: 'facts',
  facts: { namespace: 'team-x', environments: ['prod', 'staging'] },
} satisfies ManifestRead;

interface Deferred<T> {
  readonly promise: Promise<T>;
  readonly resolve: (value: T) => void;
}

const deferred = <T,>(): Deferred<T> => {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((given) => {
    resolve = given;
  });
  return { promise, resolve };
};

/** A port whose asks wait for the test: one deferred per ask, the asks and cancels kept. */
function portWithDeferredReads(): {
  readonly inspect: SourceInspect;
  readonly ask: (path: string) => AskRecord;
  readonly asks: AskRecord[];
} {
  const asks: AskRecord[] = [];
  const inspect: SourceInspect = (path, remote) => {
    const record: AskRecord = {
      path,
      remote,
      deferred: deferred<SourceRead>(),
      cancel: mock(),
    };
    asks.push(record);
    return { answer: record.deferred.promise, cancel: () => record.cancel() };
  };
  return { inspect, ask: (path) => asks.find((a) => a.path === path) as AskRecord, asks };
}

interface AskRecord {
  readonly path: string;
  readonly remote: string | null;
  readonly deferred: Deferred<SourceRead>;
  readonly cancel: ReturnType<typeof mock>;
}

/** A port that answers at once, through the ask shape the wizard owns. */
const settledPort = (git: CheckoutRead, manifest: ManifestRead): SourceInspect => {
  return () => ({
    answer: Promise.resolve({ git, manifest } satisfies SourceRead),
    cancel: mock(),
  });
};

/** The REAL adapter over fake wires — the wire shapes are the IPC's own. */
function wireHarness() {
  let nextId = 41;
  const calls: { path: string; remote: string | null; readId: number }[] = [];
  const cancels: number[] = [];
  const answers = new Map<number, AddSourceRead | Deferred<AddSourceRead>>();
  const inspect = sourceInspectOf({
    addSourceInspect: (path, remote, readId) => {
      calls.push({ path, remote, readId });
      const answer = answers.get(readId);
      if (answer !== undefined && 'promise' in answer) return answer.promise;
      return Promise.resolve(
        answer ?? {
          git: { suggestion: { ...FACTS_A, relativePath: 'svc/a', name: 'a-app' } },
          manifest: { read: { kind: 'missing' } },
        },
      );
    },
    readCancel: (readId) => {
      cancels.push(readId);
      return Promise.resolve();
    },
    nextReadId: () => {
      const id = nextId;
      nextId += 1;
      return id;
    },
    onCancelError: () => {},
  });
  return {
    inspect,
    calls,
    cancels,
    answers,
    answerWith: (readId: number, wire: AddSourceRead) => answers.set(readId, wire),
    defer: (readId: number) => {
      const hold = deferred<AddSourceRead>();
      answers.set(readId, hold);
      return hold;
    },
  };
}

/** A realistic WI-1081 wire answer: Git facts up, cue missing beside them. */
const PARTIAL_WIRE = (facts: CheckoutFacts): AddSourceRead => ({
  git: { suggestion: { ...facts } },
  manifest: { unavailable: { kind: 'no_cue' } },
});

const renderWizard = (
  inspect: SourceInspect,
  over: { onGenerate?: GenerateEntry; hints?: AddHints | null } = {},
) => {
  const onReview = mock();
  const onClose = mock();
  const { unmount } = render(
    <AddAppWizard
      target="fixture-prod"
      inspect={inspect}
      onGenerate={over.onGenerate}
      hints={over.hints}
      onReview={onReview}
      onClose={onClose}
    />,
  );
  return { user: userEvent.setup(), onReview, onClose, unmount };
};

const field = (label: string) => screen.getByLabelText(label) as HTMLInputElement;
/** The current step's label, without the stepper's number mark. */
const currentStep = () =>
  (document.querySelector('[aria-current="step"]')?.textContent ?? '').replace(/^\d+/, '');

const goLocal = async (user: ReturnType<typeof userEvent.setup>) => {
  await user.click(screen.getByRole('radio', { name: /Local checkout/ }));
};

const chooseFolder = async (user: ReturnType<typeof userEvent.setup>, path: string) => {
  await user.clear(field('Checkout directory'));
  await user.type(field('Checkout directory'), path);
  await user.tab(); // leaving the field asks the port
};

afterEach(() => {
  cleanup();
});

describe('the remote path — defaults, the Git-check choice, review args', () => {
  test('the CLI defaults stand editable and are said to be defaults; the URL suggests the name; review carries them', async () => {
    const { user, onReview } = renderWizard(settledPort(GIT_NO_GIT, MANIFEST_NO_CUE));
    // The defaults are prefilled and named as defaults — never observed facts.
    expect(field('Revision').value).toBe('main');
    expect(screen.getByText('Default: the CLI’s main. A branch, tag or SHA.')).toBeDefined();
    expect(field('Source directory').value).toBe('');
    expect(screen.getByText('Default: the repository root.')).toBeDefined();
    // The typed URL suggests the logical name — again a default, said as such — and
    // the review carries it without the field being on this step.
    await user.type(field('Repository URL'), 'https://git.example.com/acme/app.git');
    // The Git-check choice is a Source-step choice: the CLI's default probe is on.
    expect(
      (screen.getByRole('radio', { name: /Check the remote/ }) as HTMLInputElement).checked,
    ).toBe(true);
    await user.click(screen.getByRole('button', { name: 'Continue' }));
    expect(field('Destination namespace').value).toBe('apprafter');
    expect(
      screen.getByText('The namespace Argo CD creates and applies into (default).'),
    ).toBeDefined();
    await user.type(field('Environment'), 'staging');
    await user.click(screen.getByRole('button', { name: 'Review' }));
    expect(onReview).toHaveBeenCalledTimes(1);
    expect(onReview.mock.calls[0]?.[0]).toEqual({
      repoUrl: 'https://git.example.com/acme/app.git',
      revision: 'main',
      sourcePath: '',
      logicalName: 'app',
      namespace: 'apprafter',
      env: 'staging',
      project: 'apps',
      gate: 'present',
      gitProbe: 'probe',
      sourceKind: 'remote',
      localPath: null,
      localRemote: null,
    });
  });

  test('an edited default is the operator’s; the probe choice reaches review; no repo is ever contacted', async () => {
    const { user, onReview } = renderWizard(settledPort(GIT_NO_GIT, MANIFEST_NO_CUE));
    await user.type(field('Repository URL'), 'https://git.example.com/acme/app.git');
    await user.clear(field('Revision'));
    await user.type(field('Revision'), 'v2');
    await user.click(screen.getByRole('radio', { name: /Skip the check/ }));
    // The remote path never asks the port, and is never said to be validated locally.
    expect(screen.queryByText(/validated/i)).toBeNull();
    expect(screen.queryByText(/From the checkout/)).toBeNull();
    await user.click(screen.getByRole('button', { name: 'Continue' }));
    await user.click(screen.getByRole('button', { name: 'Review' }));
    expect(onReview).toHaveBeenCalledTimes(1);
    expect(onReview.mock.calls[0]?.[0]).toMatchObject({
      revision: 'v2',
      logicalName: 'app',
      gitProbe: 'skip',
      sourceKind: 'remote',
      localPath: null,
    });
    // Back: the operator's edits and the probe choice stand as they were left.
    await user.click(screen.getByRole('button', { name: 'Back' }));
    expect(field('Revision').value).toBe('v2');
    expect(
      (screen.getByRole('radio', { name: /Skip the check/ }) as HTMLInputElement).checked,
    ).toBe(true);
  });

  test('Enter and Back and Cancel never review; Review is the one ask', async () => {
    const { user, onReview, onClose } = renderWizard(settledPort(GIT_NO_GIT, MANIFEST_NO_CUE));
    // The defaults complete the source the moment the URL exists: Enter goes on to
    // the next step — still without ever reviewing.
    await user.type(field('Repository URL'), 'https://git.example.com/acme/app.git');
    await user.type(field('Repository URL'), '{Enter}');
    expect(currentStep()).toBe('Registration');
    expect(onReview).not.toHaveBeenCalled();
    // Back does not apply anything either, and the fields came back as they were left.
    await user.click(screen.getByRole('button', { name: 'Back' }));
    expect(currentStep()).toBe('Source');
    expect(field('Repository URL').value).toBe('https://git.example.com/acme/app.git');
    expect(field('Revision').value).toBe('main');
    await user.click(screen.getByRole('button', { name: 'Continue' }));
    await user.click(screen.getByRole('button', { name: 'Close' }));
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(onReview).not.toHaveBeenCalled();
  });

  test('the wizard invents no capability: no picker, no credential, no recent projects, no Generate up front', () => {
    renderWizard(settledPort(GIT_NO_GIT, MANIFEST_NO_CUE), { onGenerate: () => {} });
    expect(screen.queryByRole('button', { name: /browse|pick folder|recent/i })).toBeNull();
    expect(screen.queryByText(/credential|recent project/i)).toBeNull();
    expect(screen.queryByRole('button', { name: /generate/i })).toBeNull();
  });
});

describe('the AppProject picker — the presets beside a Custom card (WI-1164)', () => {
  test('a custom object name rides to the review; a preset click returns to the preset', async () => {
    const { user, onReview } = renderWizard(settledPort(GIT_NO_GIT, MANIFEST_NO_CUE));
    await user.type(field('Repository URL'), 'https://git.example.com/acme/app.git');
    await user.click(screen.getByRole('button', { name: 'Continue' }));
    // The Custom card reveals a BLANK typed name — never a preset silently carried
    // into a typed name — and the review waits for it.
    await user.click(screen.getByRole('radio', { name: 'Custom' }));
    const custom = field('Custom AppProject');
    expect(custom.value).toBe('');
    await user.clear(custom);
    await user.type(custom, 'team.checkout');
    await user.click(screen.getByRole('button', { name: 'Review' }));
    expect(onReview).toHaveBeenCalledTimes(1);
    expect(onReview.mock.calls[0]?.[0]).toMatchObject({ project: 'team.checkout' });
    // Back to a preset: the field goes away and the preset is the project again.
    await user.click(screen.getByRole('radio', { name: 'platform' }));
    expect(screen.queryByLabelText('Custom AppProject')).toBeNull();
    await user.click(screen.getByRole('button', { name: 'Review' }));
    expect(onReview.mock.calls[1]?.[0]).toMatchObject({ project: 'platform' });
  });

  test('an invalid custom name holds the review with the rule said on the field', async () => {
    const { user, onReview } = renderWizard(settledPort(GIT_NO_GIT, MANIFEST_NO_CUE));
    await user.type(field('Repository URL'), 'https://git.example.com/acme/app.git');
    await user.click(screen.getByRole('button', { name: 'Continue' }));
    await user.click(screen.getByRole('radio', { name: 'Custom' }));
    await user.clear(field('Custom AppProject'));
    await user.type(field('Custom AppProject'), 'Team_Checkout');
    expect((screen.getByRole('button', { name: 'Review' }) as HTMLButtonElement).disabled).toBe(
      true,
    );
    expect(screen.getByText('Lowercase letters, digits, dashes and dots only.')).toBeDefined();
    // The object name's actual shape passes — dots are legal, and the review goes on.
    await user.clear(field('Custom AppProject'));
    await user.type(field('Custom AppProject'), 'team.checkout');
    expect((screen.getByRole('button', { name: 'Review' }) as HTMLButtonElement).disabled).toBe(
      false,
    );
    await user.click(screen.getByRole('button', { name: 'Review' }));
    expect(onReview.mock.calls[0]?.[0]).toMatchObject({ project: 'team.checkout' });
  });
});

describe('the target hints — suggestions beside the free fields, never gates (WI-1163)', () => {
  const hints = (
    defaultEnvironment: DefaultEnvironmentHint,
    namespaces: NamespaceHint,
  ): AddHints => ({ defaultEnvironment, namespaces });

  const remoteToRegistration = async (user: ReturnType<typeof userEvent.setup>) => {
    await user.type(field('Repository URL'), 'https://git.example.com/acme/app.git');
    await user.click(screen.getByRole('button', { name: 'Continue' }));
  };

  /** The local path's hand entry: Git is unavailable in this fixture, so the
   * source step's own gates (URL and revision) are typed by hand before Continue,
   * and the application name belongs to the Registration step after it. */
  const localToRegistration = async (user: ReturnType<typeof userEvent.setup>) => {
    await goLocal(user);
    await chooseFolder(user, '/repo/landing');
    await waitFor(() =>
      expect(screen.getByText(/The manifest was read: namespace team-x/)).toBeDefined(),
    );
    await user.type(field('Repository URL'), 'https://git.example.com/acme/checkout.git');
    await user.clear(field('Revision'));
    await user.type(field('Revision'), 'main');
    await user.click(screen.getByRole('button', { name: 'Continue' }));
    await user.type(field('Application name'), 'checkout');
  };

  test('listed namespaces are choices beside the free field; typing still wins', async () => {
    const { user } = renderWizard(settledPort(GIT_NO_GIT, MANIFEST_NO_CUE), {
      hints: hints(
        { defaultEnvironment: 'unset' },
        { namespaces: 'listed', names: ['apprafter', 'web', 'team-x'] },
      ),
    });
    await remoteToRegistration(user);
    // ONE accessible select over EVERY name the target listed — full discovery,
    // no cap — and the field above stays the editable source of truth.
    const picker = screen.getByLabelText(
      'Existing namespaces on target fixture-prod (3) — pick one, or type a new one in the field',
    ) as HTMLSelectElement;
    expect(picker.options.length).toBe(4);
    await user.selectOptions(picker, 'web');
    expect(field('Destination namespace').value).toBe('web');
    // Typing over it still works: the choices suggest, they never gate.
    await user.clear(field('Destination namespace'));
    await user.type(field('Destination namespace'), 'team-y');
    expect(field('Destination namespace').value).toBe('team-y');
  });

  test('the select carries EVERY name — no cap, no "N more", no hidden rest', async () => {
    const names = Array.from({ length: 14 }, (_, i) => `ns-${i}`);
    const { user } = renderWizard(settledPort(GIT_NO_GIT, MANIFEST_NO_CUE), {
      hints: hints({ defaultEnvironment: 'unset' }, { namespaces: 'listed', names }),
    });
    await remoteToRegistration(user);
    const picker = screen.getByLabelText(
      'Existing namespaces on target fixture-prod (14) — pick one, or type a new one in the field',
    ) as HTMLSelectElement;
    // All fourteen ride the picker (the placeholder makes fifteen options).
    expect(picker.options.length).toBe(15);
    expect(Array.from(picker.options).map((o) => o.value)).toContain('ns-13');
    expect(screen.queryByText(/more on the cluster/)).toBeNull();
  });

  test('an answered EMPTY list is said as such, never folded into unknown', async () => {
    const { user } = renderWizard(settledPort(GIT_NO_GIT, MANIFEST_NO_CUE), {
      hints: hints({ defaultEnvironment: 'unset' }, { namespaces: 'listed', names: [] }),
    });
    await remoteToRegistration(user);
    expect(screen.getByText(/Target fixture-prod answers: it lists no namespaces/)).toBeDefined();
    expect(screen.queryByLabelText(/Existing namespaces on target/)).toBeNull();
  });

  test('a denied list names the refusal and keeps the free field', async () => {
    const { user } = renderWizard(settledPort(GIT_NO_GIT, MANIFEST_NO_CUE), {
      hints: hints({ defaultEnvironment: 'unset' }, { namespaces: 'denied', kind: 'forbidden' }),
    });
    await remoteToRegistration(user);
    expect(
      screen.getByText(
        /The cluster refused the namespace list on target fixture-prod \(forbidden\)/,
      ),
    ).toBeDefined();
  });

  test('an unknown list claims nothing — no suggestions and no emptiness', async () => {
    const { user } = renderWizard(settledPort(GIT_NO_GIT, MANIFEST_NO_CUE), {
      hints: hints({ defaultEnvironment: 'unset' }, { namespaces: 'unknown' }),
    });
    await remoteToRegistration(user);
    expect(screen.getByText(/No namespace suggestions right now/)).toBeDefined();
  });

  test('the declared default annotates its card and never picks by itself', async () => {
    const { user, onReview } = renderWizard(settledPort(GIT_NO_GIT, MANIFEST_NS), {
      hints: hints(
        { defaultEnvironment: 'declared', env: 'staging' },
        { namespaces: 'listed', names: ['apprafter'] },
      ),
    });
    await localToRegistration(user);
    // The manifest's namespace still preselects — the hints never overwrite it.
    expect(field('Destination namespace').value).toBe('team-x');
    // The cluster default is named on its card and in the words — a suggestion only.
    expect(screen.getByText("the cluster's default")).toBeDefined();
    expect(
      screen.getByText(/staging is the cluster's default — the choice stays yours/),
    ).toBeDefined();
    // The review is STILL gated: no implicit pick, the blank never a silent base.
    const review = screen.getByRole('button', { name: 'Review' }) as HTMLButtonElement;
    expect(review.disabled).toBe(true);
    // An explicit pick is the operator's; the hint words never chose.
    await user.click(screen.getByRole('radio', { name: /^staging/ }));
    expect((screen.getByRole('button', { name: 'Review' }) as HTMLButtonElement).disabled).toBe(
      false,
    );
    await user.click(screen.getByRole('button', { name: 'Review' }));
    expect(onReview.mock.calls[0]?.[0]).toMatchObject({ env: 'staging' });
  });

  test('the Base choice names what it does not carry — the default never rides it silently', async () => {
    const { user, onReview } = renderWizard(settledPort(GIT_NO_GIT, MANIFEST_NS), {
      hints: hints({ defaultEnvironment: 'declared', env: 'staging' }, { namespaces: 'unknown' }),
    });
    await localToRegistration(user);
    await user.click(screen.getByRole('radio', { name: /Base \(no environment\)/ }));
    expect(
      screen.getByText(
        /This registration is Base — the cluster's default environment \(staging\) does not ride it/,
      ),
    ).toBeDefined();
    // A deliberate Base reviews as base: env null.
    await user.click(screen.getByRole('button', { name: 'Review' }));
    expect(onReview.mock.calls[0]?.[0]).toMatchObject({ env: null });
  });

  test('a default the manifest does not declare is said, never annotated onto a card', async () => {
    const { user } = renderWizard(settledPort(GIT_NO_GIT, MANIFEST_NS), {
      hints: hints({ defaultEnvironment: 'declared', env: 'dev' }, { namespaces: 'unknown' }),
    });
    await localToRegistration(user);
    expect(
      screen.getByText(
        /The cluster's default environment is dev, which this manifest does not declare/,
      ),
    ).toBeDefined();
    expect(screen.queryByText("the cluster's default")).toBeNull();
  });

  test('an unset or unknown default says nothing; absent hints render nothing at all', async () => {
    const unset = renderWizard(settledPort(GIT_NO_GIT, MANIFEST_NO_CUE), {
      hints: hints({ defaultEnvironment: 'unset' }, { namespaces: 'unknown' }),
    });
    await remoteToRegistration(unset.user);
    expect(screen.queryByText(/cluster's default/)).toBeNull();
    cleanup();
    const old = renderWizard(settledPort(GIT_NO_GIT, MANIFEST_NO_CUE));
    await remoteToRegistration(old.user);
    expect(screen.queryByLabelText(/Existing namespaces on target/)).toBeNull();
    expect(screen.queryByText(/No namespace suggestions/)).toBeNull();
    expect(screen.queryByText(/cluster's default/)).toBeNull();
  });
});

describe('the local branch — the real adapter over partial wire answers', () => {
  test('a partial read: Git facts fill their fields, the missing cue never erases them, nothing claims validation', async () => {
    const wires = wireHarness();
    wires.answerWith(41, PARTIAL_WIRE(FACTS_A));
    const { user } = renderWizard(wires.inspect);
    await goLocal(user);
    await chooseFolder(user, '/repo/a');
    // The real callable client was asked with the owner's first id and no remote.
    expect(wires.calls).toEqual([{ path: '/repo/a', remote: null, readId: 41 }]);
    await waitFor(() => expect(field('Repository URL').value).toBe(FACTS_A.repoUrl));
    expect(field('Revision').value).toBe(FACTS_A.revision);
    expect(field('Source directory').value).toBe(FACTS_A.relativePath);
    // Each half said for itself; the Git facts stand beside the missing tool.
    expect(screen.getByText(/the checkout’s Git facts filled the fields they had/)).toBeDefined();
    expect(
      screen.getByText('The manifest was not read: cue is not available on this machine.'),
    ).toBeDefined();
    expect(screen.queryByText(/validated/i)).toBeNull();
    // The manual path stays open (the CLI's own), but says plainly what is unknown.
    expect(
      screen.getByText(
        'The manifest could not be checked: what the folder declares is unknown; registering without manifest facts on fixture-prod.',
      ),
    ).toBeDefined();
    expect((screen.getByRole('button', { name: 'Continue' }) as HTMLButtonElement).disabled).toBe(
      false,
    );
    // A missing cue is not scaffold bait, and the observed facts are said to be observed.
    expect(screen.queryByRole('button', { name: /generate/i })).toBeNull();
    expect(screen.getAllByText('From the checkout (git).').length).toBeGreaterThanOrEqual(3);
  });

  test('a folder edit cancels the retired ask through read_cancel with the owner’s id; the late answer lands nowhere', async () => {
    const wires = wireHarness();
    const first = wires.defer(41);
    const second = wires.defer(42);
    const { user } = renderWizard(wires.inspect);
    await goLocal(user);
    await chooseFolder(user, '/repo/a');
    expect(wires.calls).toEqual([{ path: '/repo/a', remote: null, readId: 41 }]);
    // The operator edits the folder: the owned native read is cancelled by its id…
    await chooseFolder(user, '/repo/b');
    await waitFor(() => expect(wires.cancels).toEqual([41]));
    expect(wires.calls).toEqual([
      { path: '/repo/a', remote: null, readId: 41 },
      { path: '/repo/b', remote: null, readId: 42 },
    ]);
    // …and the cancelled read's late answer lands nowhere.
    await act(async () => {
      first.resolve(PARTIAL_WIRE(FACTS_A));
    });
    expect(field('Repository URL').value).toBe('');
    expect(field('Revision').value).toBe('');
    // The current read's answer lands.
    await act(async () => {
      second.resolve(PARTIAL_WIRE(FACTS_B));
    });
    await waitFor(() => expect(field('Repository URL').value).toBe(FACTS_B.repoUrl));
    expect(field('Source directory').value).toBe(FACTS_B.relativePath);
  });

  test('the named remote rides to the real client; editing it retires the live ask', async () => {
    const wires = wireHarness();
    const first = wires.defer(41);
    wires.answerWith(42, PARTIAL_WIRE(FACTS_B));
    const { user } = renderWizard(wires.inspect);
    await goLocal(user);
    await chooseFolder(user, '/repo/a');
    expect(wires.calls[0]).toEqual({ path: '/repo/a', remote: null, readId: 41 });
    // Typing a named remote retires the ask; leaving the field re-reads with it named.
    await user.clear(field('Git remote'));
    await user.type(field('Git remote'), 'upstream');
    await user.tab();
    await waitFor(() =>
      expect(wires.calls[1]).toEqual({ path: '/repo/a', remote: 'upstream', readId: 42 }),
    );
    await waitFor(() => expect(wires.cancels).toEqual([41]));
    // The cancelled first ask's answer lands nowhere; the current read's own answer does.
    await act(async () => {
      first.resolve(PARTIAL_WIRE(FACTS_A));
    });
    await waitFor(() => expect(field('Repository URL').value).toBe(FACTS_B.repoUrl));
    expect(field('Source directory').value).toBe(FACTS_B.relativePath);
  });

  test('a genuinely missing manifest invites only the owner’s supplied Generate, with this wizard’s exact folder', async () => {
    const onGenerate = mock((_path: string) => {});
    const { user } = renderWizard(settledPort(GIT_NO_GIT, { kind: 'missing' }), { onGenerate });
    await goLocal(user);
    await chooseFolder(user, '/repo/a');
    // Git said its own honest word; the missing verdict invites the real callback only.
    await waitFor(() => expect(screen.getByText(/git is not available/)).toBeDefined());
    const generate = await screen.findByRole('button', { name: 'Generate the manifest' });
    await user.click(generate);
    // The callback receives THIS wizard's exact selected folder — never an unbound action.
    expect(onGenerate).toHaveBeenCalledTimes(1);
    expect(onGenerate.mock.calls[0]?.[0]).toBe('/repo/a');
    // A missing manifest refuses the local registration outright, as the CLI's own
    // step does, and names the ways out.
    const next = screen.getByRole('button', { name: 'Continue' }) as HTMLButtonElement;
    expect(next.disabled).toBe(true);
    expect(
      screen.getByText(
        'No manifest here: generate it, choose another folder, or register from a Git URL.',
      ),
    ).toBeDefined();
    // An unavailable Git read is still hand-entry fallback, never a scaffold of its own.
    expect(screen.getByText(/Enter the source fields by hand\./)).toBeDefined();
    expect(screen.queryByText(/scaffold/i)).toBeNull();
    expect(screen.queryByText(/validated/i)).toBeNull();
  });

  test('without the owner’s generator, a missing manifest shows no Generate at all', async () => {
    const { user } = renderWizard(settledPort(GIT_NO_GIT, { kind: 'missing' }));
    await goLocal(user);
    await chooseFolder(user, '/repo/a');
    await waitFor(() =>
      expect(
        screen.getByText('No manifest here: the folder holds no apprafter manifest to read.'),
      ).toBeDefined(),
    );
    expect(screen.queryByRole('button', { name: /generate/i })).toBeNull();
  });

  test('no-workload and unreadable verdicts are said for themselves and never invite a scaffold', async () => {
    const { user } = renderWizard(settledPort(GIT_OK_A, { kind: 'no-workload' }), {
      onGenerate: () => {},
    });
    await goLocal(user);
    await chooseFolder(user, '/repo/a');
    await waitFor(() =>
      expect(
        screen.getByText(
          'A manifest bundle is here, but it declares no AppRafter workload — nothing to prefill, and no scaffold over an existing package.',
        ),
      ).toBeDefined(),
    );
    expect(screen.queryByRole('button', { name: /generate/i })).toBeNull();
    // Precise wording: the manifest WAS checked, and the answer is no workload —
    // never "no manifest was checked".
    expect(screen.queryByText(/No manifest was checked/)).toBeNull();
    cleanup();
    const { user: user2 } = renderWizard(
      settledPort(GIT_OK_A, { kind: 'unreadable', why: 'cue-failed' }),
      { onGenerate: () => {} },
    );
    await goLocal(user2);
    await chooseFolder(user2, '/repo/a');
    await waitFor(() =>
      expect(
        screen.getByText('The manifest could not be read: cue ran and refused the manifest.'),
      ).toBeDefined(),
    );
    expect(screen.queryByRole('button', { name: /generate/i })).toBeNull();
    // A parse failure is the manual path too: going on says what is unknown.
    expect(
      screen.getByText(
        'The manifest could not be checked: what the folder declares is unknown; registering without manifest facts on fixture-prod.',
      ),
    ).toBeDefined();
  });

  test('Missing and NoWorkload refuse the local registration: Generate, another folder, or the Git URL mode are the ways out', async () => {
    const onGenerate = mock((_path: string) => {});
    const { user, onReview } = renderWizard(settledPort(GIT_NO_GIT, { kind: 'missing' }), {
      onGenerate,
    });
    await goLocal(user);
    await chooseFolder(user, '/repo/a');
    await waitFor(() =>
      expect(screen.getByRole('button', { name: 'Generate the manifest' })).toBeDefined(),
    );
    const next = screen.getByRole('button', { name: 'Continue' }) as HTMLButtonElement;
    // Even with every source field complete, a missing manifest is no local registration.
    await user.type(field('Repository URL'), 'https://git.example.com/acme/app.git');
    await user.clear(field('Revision'));
    await user.type(field('Revision'), 'main');
    expect(next.disabled).toBe(true);
    expect(onReview).not.toHaveBeenCalled();
    // Route one: generate — asked with this exact folder.
    await user.click(screen.getByRole('button', { name: 'Generate the manifest' }));
    expect(onGenerate.mock.calls[0]?.[0]).toBe('/repo/a');
    // Route two: another folder retires this verdict; the step is not refused before
    // the new folder's read has answered.
    await user.clear(field('Checkout directory'));
    await user.type(field('Checkout directory'), '/repo/other');
    expect((screen.getByRole('button', { name: 'Continue' }) as HTMLButtonElement).disabled).toBe(
      false,
    );
    // Route three: the deliberate switch to the Git URL mode.
    await user.click(screen.getByRole('radio', { name: /Remote repository/ }));
    expect((screen.getByRole('button', { name: 'Continue' }) as HTMLButtonElement).disabled).toBe(
      false,
    );
    // The whole time, no review was possible and none happened.
    expect(onReview).not.toHaveBeenCalled();
    cleanup();
    // NoWorkload is the other refusal: checked, but not an AppRafter workload.
    const second = renderWizard(settledPort(GIT_OK_A, { kind: 'no-workload' }), { onGenerate });
    await goLocal(second.user);
    await chooseFolder(second.user, '/repo/a');
    await waitFor(() =>
      expect(
        screen.getByText(
          'A manifest bundle is here, but it declares no AppRafter workload — nothing to prefill, and no scaffold over an existing package.',
        ),
      ).toBeDefined(),
    );
    expect((screen.getByRole('button', { name: 'Continue' }) as HTMLButtonElement).disabled).toBe(
      true,
    );
    expect(
      screen.getByText(
        'The manifest was checked: it declares no AppRafter workload — not a local registration; register from a Git URL.',
      ),
    ).toBeDefined();
    // No scaffold over an existing package, and no review either.
    expect(screen.queryByRole('button', { name: /generate/i })).toBeNull();
    expect(second.onReview).not.toHaveBeenCalled();
  });

  test('manifest facts prefill the namespace and offer the declared environments as real choices', async () => {
    const wires = wireHarness();
    wires.answerWith(41, {
      git: { suggestion: { ...FACTS_A } },
      manifest: { read: { kind: 'facts', namespace: 'team-x', environments: ['prod', 'staging'] } },
    });
    const { user, onReview } = renderWizard(wires.inspect);
    await goLocal(user);
    await chooseFolder(user, '/repo/a');
    // The namespace lives on the Registration step: the read's fact waits there.
    await user.click(screen.getByRole('button', { name: 'Continue' }));
    await waitFor(() => expect(field('Destination namespace').value).toBe('team-x'));
    // The declared environments are the deploy picker's options; picking one is an edit.
    await user.click(screen.getByRole('radio', { name: 'staging' }));
    expect(field('Environment').value).toBe('staging');
    await user.click(screen.getByRole('button', { name: 'Review' }));
    expect(onReview.mock.calls[0]?.[0]).toMatchObject({
      namespace: 'team-x',
      env: 'staging',
      sourcePath: FACTS_A.relativePath,
      sourceKind: 'local',
      localPath: '/repo/a',
      localRemote: null,
    });
    cleanup();
    // An empty environments list is base-only, said as such — never an unread folder.
    const empty = wireHarness();
    empty.answerWith(41, {
      git: { suggestion: { ...FACTS_A } },
      manifest: { read: { kind: 'facts', namespace: null, environments: [] } },
    });
    const second = renderWizard(empty.inspect);
    await goLocal(second.user);
    await chooseFolder(second.user, '/repo/a');
    // The Source step says the empty list for what it is: base only, a successful read.
    await waitFor(() =>
      expect(screen.getByText(/no environments declared \(base only\)/)).toBeDefined(),
    );
    // The Registration step says it again where the deploy is chosen.
    await second.user.click(screen.getByRole('button', { name: 'Continue' }));
    expect(screen.getByText(/declares no environments — a base-only deploy/)).toBeDefined();
    expect(field('Destination namespace').value).toBe('');
  });

  test('review carries the exact local selection: mode, folder and the named remote', async () => {
    const wires = wireHarness();
    wires.answerWith(41, PARTIAL_WIRE(FACTS_A));
    const { user, onReview } = renderWizard(wires.inspect);
    await goLocal(user);
    // The named remote is typed before the folder: leaving the field reads with it named.
    await user.type(field('Git remote'), 'upstream');
    await user.tab();
    await chooseFolder(user, '/repo/a');
    await waitFor(() => expect(field('Repository URL').value).toBe(FACTS_A.repoUrl));
    expect(wires.calls).toEqual([{ path: '/repo/a', remote: 'upstream', readId: 41 }]);
    await user.click(screen.getByRole('button', { name: 'Continue' }));
    // The local branch carries no namespace default: the operator names one.
    await user.type(field('Destination namespace'), 'apprafter');
    await user.click(screen.getByRole('button', { name: 'Review' }));
    expect(onReview.mock.calls[0]?.[0]).toMatchObject({
      sourceKind: 'local',
      localPath: '/repo/a',
      localRemote: 'upstream',
      gitProbe: 'probe',
      namespace: 'apprafter',
    });
  });

  test('facts prefill only untouched fields; a manual value stands', async () => {
    const wires = wireHarness();
    wires.answerWith(41, PARTIAL_WIRE(FACTS_A));
    const { user } = renderWizard(wires.inspect);
    // The URL is typed by hand first: no fact may take it.
    await user.type(field('Repository URL'), 'https://manual.example.com/acme/mine.git');
    await goLocal(user);
    await chooseFolder(user, '/repo/a');
    await waitFor(() => expect(field('Revision').value).toBe(FACTS_A.revision));
    expect(field('Repository URL').value).toBe('https://manual.example.com/acme/mine.git');
    expect(field('Source directory').value).toBe(FACTS_A.relativePath);
    // Step 0 shows two observed hints (revision, source path); the name's hint lives
    // on the Registration step.
    expect(screen.getAllByText('From the checkout (git).').length).toBe(2);
  });

  test('a detached HEAD is said, not guessed: no revision arrives, the field waits for the operator', async () => {
    const wires = wireHarness();
    wires.answerWith(41, {
      git: { suggestion: { ...FACTS_A, revision: null, detachedHead: true } },
      manifest: { read: { kind: 'missing' } },
    });
    const { user } = renderWizard(wires.inspect);
    await goLocal(user);
    await chooseFolder(user, '/repo/a');
    await waitFor(() =>
      expect(screen.getByText(/HEAD is detached/).textContent).toContain('enter it by hand'),
    );
    expect(field('Revision').value).toBe('');
    expect(field('Repository URL').value).toBe(FACTS_A.repoUrl);
  });

  test('two folders: nothing of the first checkout survives the second', async () => {
    const wires = wireHarness();
    wires.answerWith(41, PARTIAL_WIRE(FACTS_A));
    const { user } = renderWizard(wires.inspect);
    await goLocal(user);
    await chooseFolder(user, '/repo/a');
    await waitFor(() => expect(field('Repository URL').value).toBe(FACTS_A.repoUrl));
    const second = wires.defer(42);
    await chooseFolder(user, '/repo/b');
    await act(async () => {
      second.resolve({
        git: {
          suggestion: {
            repoUrl: null,
            name: null,
            revision: null,
            detachedHead: true,
            relativePath: null,
          },
        },
        manifest: { read: { kind: 'missing' } },
      });
    });
    await waitFor(() => expect(screen.getByText(/HEAD is detached/)).toBeDefined());
    // A's observed values are gone — blanks, not defaults for B.
    expect(field('Repository URL').value).toBe('');
    expect(field('Revision').value).toBe('');
    expect(field('Source directory').value).toBe('');
    expect(screen.queryByText(/From the checkout/)).toBeNull();
    // And the manual fallback stands for the fields the checkout could not answer —
    // but a folder whose manifest is Missing is never a local registration: the step
    // is refused until it is generated, another folder is chosen, or the Git URL mode.
    const next = screen.getByRole('button', { name: 'Continue' }) as HTMLButtonElement;
    await user.type(field('Repository URL'), 'https://manual.example.com/acme/mine.git');
    await user.type(field('Revision'), 'main');
    expect(next.disabled).toBe(true);
    expect(
      screen.getByText(
        'No manifest here: generate it, choose another folder, or register from a Git URL.',
      ),
    ).toBeDefined();
  });

  test('a rejected ask ends the read as unavailable — no stuck spinner, no raw error', async () => {
    const boom = mock(
      (_asked: string, _remote: string | null): SourceInspectAsk => ({
        answer: Promise.reject(new Error('disk blew up')),
        cancel: () => {},
      }),
    );
    const { user } = renderWizard(boom);
    await goLocal(user);
    await chooseFolder(user, '/repo/boom');
    await waitFor(() => expect(screen.getByText(/could not be read/)).toBeDefined());
    expect(screen.queryByText(/disk blew up/)).toBeNull();
    expect(screen.queryByText(/Reading \/repo\/boom/)).toBeNull();
    expect(screen.getByText(/Enter the source fields by hand\./)).toBeDefined();
    await user.type(field('Repository URL'), 'https://git.example.com/acme/app.git');
    await user.type(field('Revision'), 'main');
    expect((screen.getByRole('button', { name: 'Continue' }) as HTMLButtonElement).disabled).toBe(
      false,
    );
  });

  test('Enter never bypasses a chosen folder: it starts the read, waits, then goes on', async () => {
    const wires = wireHarness();
    const hold = wires.defer(41);
    const { user } = renderWizard(wires.inspect);
    await goLocal(user);
    await user.type(field('Repository URL'), 'https://git.example.com/acme/app.git');
    await user.clear(field('Revision'));
    await user.type(field('Revision'), 'main');
    await user.clear(field('Checkout directory'));
    await user.type(field('Checkout directory'), '/repo/a');
    // Enter with an unread folder starts the read; the step does not move.
    await user.type(field('Checkout directory'), '{Enter}');
    expect(wires.calls).toEqual([{ path: '/repo/a', remote: null, readId: 41 }]);
    expect(screen.getByText('Reading /repo/a…')).toBeDefined();
    const next = screen.getByRole('button', { name: 'Continue' }) as HTMLButtonElement;
    expect(next.disabled).toBe(true);
    // The answer lands, the button waits no more, and only then does Enter go on.
    await act(async () => {
      hold.resolve(PARTIAL_WIRE(FACTS_A));
    });
    await waitFor(() => expect(next.disabled).toBe(false));
    await user.type(field('Revision'), '{Enter}');
    expect(currentStep()).toBe('Registration');
  });

  test('a source switch cancels the live ask and its late answer lands nowhere', async () => {
    const port = portWithDeferredReads();
    const { user } = renderWizard(port.inspect);
    await goLocal(user);
    await chooseFolder(user, '/repo/a');
    const asked = port.ask('/repo/a');
    expect(asked).toBeDefined();
    // The source kind changes while the read is in flight: the ask is cancelled…
    await user.click(screen.getByRole('radio', { name: /Remote repository/ }));
    expect(asked?.cancel).toHaveBeenCalledTimes(1);
    await act(async () => {
      asked?.deferred.resolve({ git: GIT_OK_A, manifest: MANIFEST_NS });
    });
    // …and nothing of it lands: the remote branch carries its defaults, not the
    // abandoned checkout's facts, and neither half's hint survives the switch.
    expect(field('Repository URL').value).toBe('');
    expect(field('Revision').value).toBe('main');
    expect(screen.queryByText(/From the checkout/)).toBeNull();
    expect(screen.queryByText(/From the manifest/)).toBeNull();
  });

  test('going away cancels the owned native read: the read id dies with the mount', async () => {
    const port = portWithDeferredReads();
    const { user, unmount } = renderWizard(port.inspect);
    await goLocal(user);
    await chooseFolder(user, '/repo/a');
    const asked = port.ask('/repo/a');
    expect(asked).toBeDefined();
    unmount();
    expect(asked?.cancel).toHaveBeenCalledTimes(1);
  });

  test('under StrictMode the double setup keeps the read alive and landing', async () => {
    const port = portWithDeferredReads();
    const onReview = mock();
    const onClose = mock();
    render(
      <StrictMode>
        <AddAppWizard
          target="fixture-prod"
          inspect={port.inspect}
          onReview={onReview}
          onClose={onClose}
        />
      </StrictMode>,
    );
    const user = userEvent.setup();
    await goLocal(user);
    await chooseFolder(user, '/repo/a');
    const asked = port.ask('/repo/a');
    expect(asked).toBeDefined();
    await act(async () => {
      asked?.deferred.resolve({ git: GIT_OK_A, manifest: MANIFEST_NS });
    });
    // The answer of the surviving mount lands on the observed fields.
    await waitFor(() => expect(field('Source directory').value).toBe(FACTS_A.relativePath));
    expect(field('Revision').value).toBe(FACTS_A.revision);
    expect(screen.getAllByText('From the checkout (git).').length).toBeGreaterThanOrEqual(2);
    // Only the one ask of the surviving lifetime exists, and it was not cancelled.
    expect(port.asks).toHaveLength(1);
    expect(port.asks[0]?.cancel).not.toHaveBeenCalled();
    // The manifest half lands too: the namespace waits on the Registration step.
    await user.click(screen.getByRole('button', { name: 'Continue' }));
    expect(field('Destination namespace').value).toBe('team-x');
  });
});

describe('the generate return — the one-use reinspection callback (WI-1092)', () => {
  /** A realistic WI-1081 wire answer whose manifest half is genuinely missing. */
  const MISSING_WIRE = (facts: CheckoutFacts): AddSourceRead => ({
    git: { suggestion: { ...facts } },
    manifest: { read: { kind: 'missing' } },
  });
  /** The wire answer after a real write: Git facts beside an observed namespace and envs. */
  const GENERATED_WIRE = (facts: CheckoutFacts): AddSourceRead => ({
    git: { suggestion: { ...facts } },
    manifest: { read: { kind: 'facts', namespace: 'team-x', environments: ['prod', 'staging'] } },
  });

  /** An owner entry that keeps every one-use callback it was handed, for the test to fire. */
  const entryCapturing = () => {
    const fired: (() => void)[] = [];
    const onGenerate = mock((_path: string, reinspect: () => void) => {
      fired.push(reinspect);
    });
    return { onGenerate, fired };
  };

  test('a confirmed write asks ONE fresh read of the exact folder and remote; observed facts land, hand-edited fields stand, nothing registers', async () => {
    const wires = wireHarness();
    wires.answerWith(41, MISSING_WIRE(FACTS_A));
    const fresh = wires.defer(42);
    const { onGenerate, fired } = entryCapturing();
    const { user, onReview } = renderWizard(wires.inspect, { onGenerate });
    await goLocal(user);
    // The named remote belongs to the exact selection: the re-read must ask it again.
    await user.type(field('Git remote'), 'upstream');
    await user.tab();
    await chooseFolder(user, '/repo/a');
    await waitFor(() => expect(field('Revision').value).toBe(FACTS_A.revision));
    expect(
      screen.getByText('No manifest here: the folder holds no apprafter manifest to read.'),
    ).toBeDefined();
    // One Git field is the operator's word: no re-read may take it back.
    await user.clear(field('Revision'));
    await user.type(field('Revision'), 'my-hand-branch');
    // Generate hands the exact folder and the one-use callback — and reads nothing yet.
    await user.click(screen.getByRole('button', { name: 'Generate the manifest' }));
    expect(onGenerate).toHaveBeenCalledTimes(1);
    expect(onGenerate.mock.calls[0]?.[0]).toBe('/repo/a');
    expect(fired).toHaveLength(1);
    expect(wires.calls).toEqual([{ path: '/repo/a', remote: 'upstream', readId: 41 }]);
    // A dismissal with no write calls nothing — there is no re-read on its own.
    // The write is confirmed: exactly ONE new read, same folder, same named remote.
    await act(async () => {
      fired[0]?.();
    });
    expect(wires.calls).toEqual([
      { path: '/repo/a', remote: 'upstream', readId: 41 },
      { path: '/repo/a', remote: 'upstream', readId: 42 },
    ]);
    // One use: a second call asks for nothing.
    await act(async () => {
      fired[0]?.();
    });
    expect(wires.calls).toHaveLength(2);
    // The real-shaped answer lands whole: manifest facts beside Git's, as one read.
    await act(async () => {
      fresh.resolve(GENERATED_WIRE(FACTS_A));
    });
    await waitFor(() =>
      expect(
        screen.getByText('The manifest was read: namespace team-x; environments: prod, staging.'),
      ).toBeDefined(),
    );
    // Generate is over: a present manifest invites no scaffold.
    expect(screen.queryByRole('button', { name: /generate/i })).toBeNull();
    // The operator's Git field stands over the fresh read's own facts.
    expect(field('Revision').value).toBe('my-hand-branch');
    // The step never moved and nothing registered on its own.
    expect(currentStep()).toBe('Source');
    expect(onReview).not.toHaveBeenCalled();
    // The observed namespace and the declared environments wait on the Registration step.
    await user.click(screen.getByRole('button', { name: 'Continue' }));
    await waitFor(() => expect(field('Destination namespace').value).toBe('team-x'));
    expect(screen.getByRole('radio', { name: 'staging' })).toBeDefined();
    expect(onReview).not.toHaveBeenCalled();
  });

  test('an earlier callback cannot re-read after the selection moved away and back (A→B→A)', async () => {
    const wires = wireHarness();
    const first = wires.defer(41);
    const second = wires.defer(42);
    wires.answerWith(43, MISSING_WIRE(FACTS_A));
    const { onGenerate, fired } = entryCapturing();
    const { user } = renderWizard(wires.inspect, { onGenerate });
    await goLocal(user);
    await chooseFolder(user, '/repo/a');
    // A answers missing: the operator presses Generate, the callback arms for A's read.
    await act(async () => {
      first.resolve(MISSING_WIRE(FACTS_A));
    });
    await user.click(await screen.findByRole('button', { name: 'Generate the manifest' }));
    expect(wires.calls).toEqual([{ path: '/repo/a', remote: null, readId: 41 }]);
    // The operator moves to B, whose read answers…
    await chooseFolder(user, '/repo/b');
    await act(async () => {
      second.resolve(MISSING_WIRE(FACTS_B));
    });
    await waitFor(() => expect(field('Repository URL').value).toBe(FACTS_B.repoUrl));
    // …and back to A: a fresh read of A answers (43) — a new generation either way.
    await chooseFolder(user, '/repo/a');
    await waitFor(() => expect(field('Repository URL').value).toBe(FACTS_A.repoUrl));
    expect(wires.calls).toHaveLength(3);
    // The callback armed for the first A is retired: firing it re-reads nothing…
    await act(async () => {
      fired[0]?.();
    });
    expect(wires.calls).toHaveLength(3);
    // …twice — one use, spent; what shows is the current read's, never a stale one.
    await act(async () => {
      fired[0]?.();
    });
    expect(wires.calls).toHaveLength(3);
    expect(field('Repository URL').value).toBe(FACTS_A.repoUrl);
  });

  test('a named-remote change retires the armed callback: no re-read, the newer read stands', async () => {
    const wires = wireHarness();
    wires.answerWith(41, MISSING_WIRE(FACTS_A));
    const second = wires.defer(42);
    const { onGenerate, fired } = entryCapturing();
    const { user } = renderWizard(wires.inspect, { onGenerate });
    await goLocal(user);
    await chooseFolder(user, '/repo/a');
    await waitFor(() =>
      expect(screen.getByRole('button', { name: 'Generate the manifest' })).toBeDefined(),
    );
    await user.click(screen.getByRole('button', { name: 'Generate the manifest' }));
    expect(wires.calls).toEqual([{ path: '/repo/a', remote: null, readId: 41 }]);
    // The named remote changes: the armed selection is over, and leaving the field
    // starts the newer read with the remote named.
    await user.clear(field('Git remote'));
    await user.type(field('Git remote'), 'upstream');
    await user.tab();
    await waitFor(() => expect(wires.calls).toHaveLength(2));
    await act(async () => {
      fired[0]?.();
    });
    expect(wires.calls).toEqual([
      { path: '/repo/a', remote: null, readId: 41 },
      { path: '/repo/a', remote: 'upstream', readId: 42 },
    ]);
    // The newer read answers and lands; the retired callback contributed nothing.
    await act(async () => {
      second.resolve(MISSING_WIRE(FACTS_B));
    });
    await waitFor(() => expect(field('Repository URL').value).toBe(FACTS_B.repoUrl));
  });

  test('a callback outliving the mount re-reads nothing', async () => {
    const wires = wireHarness();
    wires.answerWith(41, MISSING_WIRE(FACTS_A));
    const { onGenerate, fired } = entryCapturing();
    const { user, unmount } = renderWizard(wires.inspect, { onGenerate });
    await goLocal(user);
    await chooseFolder(user, '/repo/a');
    await waitFor(() =>
      expect(screen.getByRole('button', { name: 'Generate the manifest' })).toBeDefined(),
    );
    await user.click(screen.getByRole('button', { name: 'Generate the manifest' }));
    unmount();
    // The late confirmed write arrives to a gone form: no read, no dispatch of any kind.
    await act(async () => {
      fired[0]?.();
    });
    expect(wires.calls).toEqual([{ path: '/repo/a', remote: null, readId: 41 }]);
  });

  test('a frame held still (busy) refuses the one call; a spent callback stays spent', async () => {
    const wires = wireHarness();
    wires.answerWith(41, MISSING_WIRE(FACTS_A));
    const { onGenerate, fired } = entryCapturing();
    const onReview = mock();
    const onClose = mock();
    const wizard = (busy: boolean) => (
      <AddAppWizard
        target="fixture-prod"
        inspect={wires.inspect}
        onGenerate={onGenerate}
        onReview={onReview}
        busy={busy}
        onClose={onClose}
      />
    );
    const { rerender } = render(wizard(false));
    const user = userEvent.setup();
    await goLocal(user);
    await chooseFolder(user, '/repo/a');
    await waitFor(() =>
      expect(screen.getByRole('button', { name: 'Generate the manifest' })).toBeDefined(),
    );
    await user.click(screen.getByRole('button', { name: 'Generate the manifest' }));
    expect(wires.calls).toEqual([{ path: '/repo/a', remote: null, readId: 41 }]);
    // The review's work holds the frame: the one call lands nowhere…
    rerender(wizard(true));
    await act(async () => {
      fired[0]?.();
    });
    expect(wires.calls).toEqual([{ path: '/repo/a', remote: null, readId: 41 }]);
    // …and the callback stays spent once the frame moves again.
    rerender(wizard(false));
    await act(async () => {
      fired[0]?.();
    });
    expect(wires.calls).toEqual([{ path: '/repo/a', remote: null, readId: 41 }]);
  });
});

describe('the declared environment is an explicit choice (WI-1162)', () => {
  const MANIFEST_DEVPROD: ManifestRead = {
    kind: 'facts',
    facts: { namespace: 'team-x', environments: ['dev', 'prod'] },
  };
  /** The WIRE shape of the same read (flat facts), for the real adapter's harness. */
  const WIRE_DEVPROD: AddSourceRead = {
    git: { suggestion: { ...FACTS_A } },
    manifest: { read: { kind: 'facts', namespace: 'team-x', environments: ['dev', 'prod'] } },
  };
  /** The exact local journey to the Registration step, the read answered before any choice. */
  const toRegistration = async (user: ReturnType<typeof userEvent.setup>) => {
    await goLocal(user);
    await chooseFolder(user, '/repo/a');
    await waitFor(() => expect(field('Repository URL').value).toBe(FACTS_A.repoUrl));
    await user.click(screen.getByRole('button', { name: 'Continue' }));
    await waitFor(() => expect(field('Destination namespace').value).toBe('team-x'));
  };

  test('an untouched blank is no choice: no card checked, the base name never advertised, the review held', async () => {
    const { user, onReview } = renderWizard(settledPort(GIT_OK_A, MANIFEST_DEVPROD));
    await toRegistration(user);
    expect(field('Environment').value).toBe('');
    expect((screen.getByRole('radio', { name: 'dev' }) as HTMLInputElement).checked).toBe(false);
    expect((screen.getByRole('radio', { name: 'prod' }) as HTMLInputElement).checked).toBe(false);
    expect(
      (screen.getByRole('radio', { name: 'Base (no environment)' }) as HTMLInputElement).checked,
    ).toBe(false);
    expect(
      screen.getByText(
        'Pick a declared environment — or Base. An untouched blank is never a base deploy.',
      ),
    ).toBeDefined();
    // The base registration the untouched blank would silently make is never advertised.
    expect(screen.queryByText(/Argo CD will register/)).toBeNull();
    const review = screen.getByRole('button', { name: 'Review' }) as HTMLButtonElement;
    expect(review.disabled).toBe(true);
    await user.click(review);
    expect(onReview).not.toHaveBeenCalled();
  });

  test('an explicit environment names the registration: a-app-dev, and dev rides to the review', async () => {
    const { user, onReview } = renderWizard(settledPort(GIT_OK_A, MANIFEST_DEVPROD));
    await toRegistration(user);
    await user.click(screen.getByRole('radio', { name: 'dev' }));
    expect(field('Environment').value).toBe('dev');
    expect(screen.getByText('Argo CD will register ‘a-app-dev’.')).toBeDefined();
    const review = screen.getByRole('button', { name: 'Review' }) as HTMLButtonElement;
    expect(review.disabled).toBe(false);
    await user.click(review);
    expect(onReview).toHaveBeenCalledTimes(1);
    expect(onReview.mock.calls[0]?.[0]).toMatchObject({
      env: 'dev',
      logicalName: 'a-app',
      namespace: 'team-x',
      sourceKind: 'local',
      localPath: '/repo/a',
    });
  });

  test('a deliberate base is its own choice: the plain name, and null rides to the review', async () => {
    const { user, onReview } = renderWizard(settledPort(GIT_OK_A, MANIFEST_DEVPROD));
    await toRegistration(user);
    await user.click(screen.getByRole('radio', { name: 'Base (no environment)' }));
    expect(field('Environment').value).toBe('');
    expect(
      (screen.getByRole('radio', { name: 'Base (no environment)' }) as HTMLInputElement).checked,
    ).toBe(true);
    expect((screen.getByRole('radio', { name: 'dev' }) as HTMLInputElement).checked).toBe(false);
    expect(screen.getByText('Argo CD will register ‘a-app’.')).toBeDefined();
    const review = screen.getByRole('button', { name: 'Review' }) as HTMLButtonElement;
    expect(review.disabled).toBe(false);
    await user.click(review);
    expect(onReview).toHaveBeenCalledTimes(1);
    expect(onReview.mock.calls[0]?.[0]).toMatchObject({ env: null, logicalName: 'a-app' });
  });

  test('deleting the environment text is no choice at all: the review waits again, never a base', async () => {
    const { user, onReview } = renderWizard(settledPort(GIT_OK_A, MANIFEST_DEVPROD));
    await toRegistration(user);
    // An explicit env first…
    await user.click(screen.getByRole('radio', { name: 'dev' }));
    expect(screen.getByText('Argo CD will register ‘a-app-dev’.')).toBeDefined();
    // …then the text deleted by hand: no card stands, no name is advertised, and the
    // review is held again — a cleared field is never a silent base deploy.
    await user.clear(field('Environment'));
    expect(field('Environment').value).toBe('');
    expect((screen.getByRole('radio', { name: 'dev' }) as HTMLInputElement).checked).toBe(false);
    expect(
      (screen.getByRole('radio', { name: 'Base (no environment)' }) as HTMLInputElement).checked,
    ).toBe(false);
    expect(screen.queryByText(/Argo CD will register/)).toBeNull();
    const review = screen.getByRole('button', { name: 'Review' }) as HTMLButtonElement;
    expect(review.disabled).toBe(true);
    await user.click(review);
    expect(onReview).not.toHaveBeenCalled();
    // …until the Base card is pressed deliberately.
    await user.click(screen.getByRole('radio', { name: 'Base (no environment)' }));
    expect((review as HTMLButtonElement).disabled).toBe(false);
    expect(screen.getByText('Argo CD will register ‘a-app’.')).toBeDefined();
  });

  test('a changed folder’s fresh answer retires a choice it does not declare; the review waits again', async () => {
    const wires = wireHarness();
    wires.answerWith(41, WIRE_DEVPROD);
    const second = wires.defer(42);
    const { user, onReview } = renderWizard(wires.inspect);
    await goLocal(user);
    await chooseFolder(user, '/repo/a');
    await waitFor(() => expect(field('Repository URL').value).toBe(FACTS_A.repoUrl));
    await user.click(screen.getByRole('button', { name: 'Continue' }));
    await user.click(screen.getByRole('radio', { name: 'dev' }));
    // Back: another folder, whose manifest declares only staging.
    await user.click(screen.getByRole('button', { name: 'Back' }));
    await chooseFolder(user, '/repo/b');
    await act(async () => {
      second.resolve({
        git: { suggestion: { ...FACTS_B } },
        manifest: { read: { kind: 'facts', namespace: 'team-y', environments: ['staging'] } },
      });
    });
    await waitFor(() => expect(field('Repository URL').value).toBe(FACTS_B.repoUrl));
    await user.click(screen.getByRole('button', { name: 'Continue' }));
    // The dev choice did not survive B's manifest: no stale card, no stale text, and
    // the review is held again until a fresh explicit choice is made.
    expect(field('Environment').value).toBe('');
    expect(screen.queryByRole('radio', { name: 'dev' })).toBeNull();
    expect((screen.getByRole('radio', { name: 'staging' }) as HTMLInputElement).checked).toBe(
      false,
    );
    expect(screen.queryByText(/Argo CD will register/)).toBeNull();
    const review = screen.getByRole('button', { name: 'Review' }) as HTMLButtonElement;
    expect(review.disabled).toBe(true);
    await user.click(review);
    expect(onReview).not.toHaveBeenCalled();
  });

  test('a base-only manifest keeps the old flow: the blank field is the base deploy', async () => {
    const { user, onReview } = renderWizard(
      settledPort(GIT_OK_A, { kind: 'facts', facts: { namespace: null, environments: [] } }),
    );
    await goLocal(user);
    await chooseFolder(user, '/repo/a');
    await waitFor(() =>
      expect(screen.getByText(/no environments declared \(base only\)/)).toBeDefined(),
    );
    await user.click(screen.getByRole('button', { name: 'Continue' }));
    expect(screen.getByText(/declares no environments — a base-only deploy/)).toBeDefined();
    // No choice cards at all — and the untouched blank still reviews as the base deploy.
    expect(screen.queryByRole('radio', { name: 'Base (no environment)' })).toBeNull();
    await user.type(field('Destination namespace'), 'apprafter');
    const review = screen.getByRole('button', { name: 'Review' }) as HTMLButtonElement;
    expect(review.disabled).toBe(false);
    await user.click(review);
    expect(onReview.mock.calls[0]?.[0]).toMatchObject({ env: null, sourceKind: 'local' });
  });
});
