// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The real adapter's facts (WI-1088): the WI-1081 wire's two halves map whole and
// independently onto the wizard's shapes, every ask rides the OWNER's allocated ReadId
// through the real callable `addSourceInspect`, a retired ask's id goes back through
// `read_cancel` exactly once with a refusal routed to the owner's sink unswallowed, and
// nothing is invented for a shape the wire does not carry.
import { describe, expect, test } from 'bun:test';
import type { AddSourceRead } from '../../../ipc/generated/AddSourceRead';
import type { CheckoutSource } from '../../../ipc/generated/CheckoutSource';
import type { ManifestReadUnavailable } from '../../../ipc/generated/ManifestReadUnavailable';
import type { SelectedManifestRead } from '../../../ipc/generated/SelectedManifestRead';
import type { UnreadableWhy } from '../../../ipc/generated/UnreadableWhy';
import { gitReadOf, manifestReadOf, sourceInspectOf } from './adapter';
import type { ManifestUnavailableWhy, ManifestUnreadableWhy } from './model';

const SUGGESTION_WIRE: CheckoutSource = {
  suggestion: {
    repoUrl: 'https://git.example.com/acme/app.git',
    name: 'app',
    revision: 'main',
    detachedHead: false,
    relativePath: '/',
  },
};

const GIT_NO_GIT: CheckoutSource = { unavailable: { kind: 'no_git' } };

const manifestFactsWire = (
  namespace: string | null,
  environments: string[],
): SelectedManifestRead => ({
  kind: 'facts',
  namespace,
  environments,
});

describe('gitReadOf — the Git half, mapped whole', () => {
  test('the suggestion lands as the facts the wire carried, absent stays null', () => {
    expect(gitReadOf(SUGGESTION_WIRE)).toEqual({
      kind: 'facts',
      facts: {
        repoUrl: 'https://git.example.com/acme/app.git',
        name: 'app',
        revision: 'main',
        detachedHead: false,
        relativePath: '/',
      },
    });
    expect(
      gitReadOf({
        suggestion: {
          repoUrl: null,
          name: null,
          revision: null,
          detachedHead: true,
          relativePath: null,
        },
      }),
    ).toEqual({
      kind: 'facts',
      facts: { repoUrl: null, name: null, revision: null, detachedHead: true, relativePath: null },
    });
  });

  test('no git and unrunnable stay the typed unavailability, the detail kept', () => {
    expect(gitReadOf(GIT_NO_GIT)).toEqual({ kind: 'unavailable', why: 'no-git' });
    expect(gitReadOf({ unavailable: { kind: 'unrunnable', detail: 'git died' } })).toEqual({
      kind: 'unavailable',
      why: 'unrunnable',
      detail: 'git died',
    });
  });
});

describe('manifestReadOf — the manifest half, mapped whole', () => {
  test('the two picker facts land as they were read', () => {
    expect(manifestReadOf({ read: manifestFactsWire('team-x', ['prod', 'staging']) })).toEqual({
      kind: 'facts',
      facts: { namespace: 'team-x', environments: ['prod', 'staging'] },
    });
    expect(manifestReadOf({ read: manifestFactsWire(null, []) })).toEqual({
      kind: 'facts',
      facts: { namespace: null, environments: [] },
    });
  });

  test('missing and no-workload are distinct verdicts, never folded', () => {
    expect(manifestReadOf({ read: { kind: 'missing' } })).toEqual({ kind: 'missing' });
    expect(manifestReadOf({ read: { kind: 'no_workload' } })).toEqual({ kind: 'no-workload' });
  });

  test('every unreadable why maps, nothing invented', () => {
    const pairs: [UnreadableWhy, ManifestUnreadableWhy][] = [
      ['link_out_of_selection', 'link-out-of-selection'],
      ['unreadable_input', 'unreadable-input'],
      ['empty_bundle', 'empty-bundle'],
      ['cue_unavailable', 'cue-unavailable'],
      ['cue_failed', 'cue-failed'],
      ['cue_timed_out', 'cue-timed-out'],
    ];
    for (const [wire, model] of pairs) {
      expect(manifestReadOf({ read: { kind: 'unreadable', why: wire } })).toEqual({
        kind: 'unreadable',
        why: model,
      });
    }
  });

  test("the read's unavailability maps: no cue, an unusable selection, an unreadable folder", () => {
    const pairs: [ManifestReadUnavailable['kind'], ManifestUnavailableWhy][] = [
      ['no_cue', 'no-cue'],
      ['invalid_selection', 'invalid-selection'],
      ['unreadable_folder', 'unreadable-folder'],
    ];
    for (const [wire, model] of pairs) {
      expect(manifestReadOf({ unavailable: { kind: wire } })).toEqual({
        kind: 'unavailable',
        why: model,
      });
    }
  });
});

describe('sourceInspectOf — the real callable port', () => {
  /** The wires a test drives: the calls, the cancels, the sink — and its answers. */
  interface Wires {
    readonly calls: { path: string; remote: string | null; readId: number }[];
    readonly cancels: number[];
    readonly cancelErrors: unknown[];
    readonly answers: Map<number, AddSourceRead>;
    readonly cancelRejections: Map<number, unknown>;
  }

  const wires = (over: Partial<Wires> = {}): Wires => ({
    calls: [],
    cancels: [],
    cancelErrors: [],
    answers: new Map(),
    cancelRejections: new Map(),
    ...over,
  });

  const portOf = (w: Wires) => {
    let nextId = 41;
    return sourceInspectOf({
      addSourceInspect: (path, remote, readId) => {
        w.calls.push({ path, remote, readId });
        return Promise.resolve(
          w.answers.get(readId) ?? {
            git: SUGGESTION_WIRE,
            manifest: { read: manifestFactsWire(null, []) },
          },
        );
      },
      readCancel: (readId) => {
        w.cancels.push(readId);
        const rejection = w.cancelRejections.get(readId);
        return rejection !== undefined ? Promise.reject(rejection) : Promise.resolve();
      },
      // The owner's allocator: app-unique, never a second counter beside it.
      nextReadId: () => {
        const id = nextId;
        nextId += 1;
        return id;
      },
      onCancelError: (reason) => {
        w.cancelErrors.push(reason);
      },
    });
  };

  test('every ask allocates its ReadId from the owner and passes folder and remote through', async () => {
    const w = wires();
    const inspect = portOf(w);
    const read = await inspect('/repo/a', null).answer;
    expect(w.calls).toEqual([{ path: '/repo/a', remote: null, readId: 41 }]);
    // The halves land together and whole.
    expect(read.git).toEqual({
      kind: 'facts',
      facts: {
        repoUrl: 'https://git.example.com/acme/app.git',
        name: 'app',
        revision: 'main',
        detachedHead: false,
        relativePath: '/',
      },
    });
    expect(read.manifest).toEqual({ kind: 'facts', facts: { namespace: null, environments: [] } });
    // The named remote rides as it was asked; the next ask takes the owner's next id.
    inspect('/repo/b', 'upstream');
    expect(w.calls[1]).toEqual({ path: '/repo/b', remote: 'upstream', readId: 42 });
  });

  test("cancel gives the ask's own id up through read_cancel exactly once", async () => {
    const w = wires();
    const ask = portOf(w)('/repo/a', null);
    expect(w.calls[0]?.readId).toBe(41);
    ask.cancel();
    ask.cancel(); // a second retire is nothing
    await Promise.resolve();
    expect(w.cancels).toEqual([41]);
    expect(w.cancelErrors).toEqual([]);
  });

  test("a refused cancel is routed to the owner's sink, unswallowed", async () => {
    const boom = { code: 'X', message: 'refused' };
    const w = wires({ cancelRejections: new Map([[41, boom]]) });
    const ask = portOf(w)('/repo/a', null);
    ask.cancel();
    await Promise.resolve();
    await Promise.resolve();
    expect(w.cancels).toEqual([41]);
    expect(w.cancelErrors).toEqual([boom]);
  });

  test('a partial wire answer — one half up, the other down — maps whole', async () => {
    const partial = {
      git: GIT_NO_GIT,
      manifest: { read: { kind: 'missing' } },
    } as AddSourceRead;
    const w = wires({ answers: new Map([[41, partial]]) });
    const read = await portOf(w)('/repo/a', null).answer;
    expect(read.git).toEqual({ kind: 'unavailable', why: 'no-git' });
    expect(read.manifest).toEqual({ kind: 'missing' });
  });
});
