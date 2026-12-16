// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Add wizard's REAL source-inspection port (WI-1088): the delivered IPC client
// (WI-1081's `addSourceInspect` beside the existing `read_cancel`) adapted onto the
// wizard's `SourceInspect`. Every ask allocates its ReadId from the OWNER's app-unique
// allocator — the tab owner's own ids, never a private counter — and carries the
// chosen folder and the named remote (the wizard passes `null` for the native `origin`
// default). The ask's own `cancel` gives the id up through `read_cancel` exactly once;
// the wizard calls it when the ask stops being current (a folder or remote edit, a
// source switch, a newer ask, the mount going away), and a refused cancel is routed to
// the owner's sink unmodified and unswallowed, never silently eaten.
//
// The wire's two halves are mapped whole and independently onto the wizard's shapes:
// `CheckoutSource` → the Git half, `AddSourceManifest` → the manifest half — kebab-case
// names, every absent fact kept absent (`null`), no variant ever folded into another,
// nothing invented for a shape the wire does not carry, and no credential ever
// surfaces (the wire's repoUrl is already the presentable, credential-cut form).
import type { AddSourceManifest } from '../../../ipc/generated/AddSourceManifest';
import type { AddSourceRead } from '../../../ipc/generated/AddSourceRead';
import type { CheckoutSource } from '../../../ipc/generated/CheckoutSource';
import type { ReadId } from '../../../ipc/generated/ReadId';
import type { SelectedManifestRead } from '../../../ipc/generated/SelectedManifestRead';
import type { UnreadableWhy } from '../../../ipc/generated/UnreadableWhy';
import type {
  CheckoutRead,
  ManifestRead,
  ManifestUnavailableWhy,
  ManifestUnreadableWhy,
  SourceInspect,
} from './model';

/** The frozen D6Api methods the adapter rides, plus the owner's id allocator and sink. */
export interface SourceInspectWires {
  /** The D6 wire method, as `api.addSourceInspect` implements it. */
  readonly addSourceInspect: (
    path: string,
    remote: string | null,
    readId: ReadId,
  ) => Promise<AddSourceRead>;
  /** The existing `read_cancel`; a retired ask's id is given up through it once. */
  readonly readCancel: (readId: ReadId) => Promise<void>;
  /** The ONE app-unique ReadId allocator the owner carries; no counter is made here. */
  readonly nextReadId: () => ReadId;
  /** Where a refused `read_cancel`'s reason goes, unmodified and unswallowed. */
  readonly onCancelError: (reason: unknown) => void;
}

/** The Git half, mapped whole: the suggestion, or why no read was possible. */
export function gitReadOf(wire: CheckoutSource): CheckoutRead {
  if ('suggestion' in wire) {
    const s = wire.suggestion;
    return {
      kind: 'facts',
      facts: {
        repoUrl: s.repoUrl,
        name: s.name,
        revision: s.revision,
        detachedHead: s.detachedHead,
        relativePath: s.relativePath,
      },
    };
  }
  const unavailable = wire.unavailable;
  return unavailable.kind === 'no_git'
    ? { kind: 'unavailable', why: 'no-git' }
    : { kind: 'unavailable', why: 'unrunnable', detail: unavailable.detail };
}

/** Why a present manifest cannot be read or evaluated, in the wizard's words. */
function unreadableWhyOf(why: UnreadableWhy): ManifestUnreadableWhy {
  switch (why) {
    case 'link_out_of_selection':
      return 'link-out-of-selection';
    case 'unreadable_input':
      return 'unreadable-input';
    case 'empty_bundle':
      return 'empty-bundle';
    case 'cue_unavailable':
      return 'cue-unavailable';
    case 'cue_failed':
      return 'cue-failed';
    case 'cue_timed_out':
      return 'cue-timed-out';
  }
}

/** Why the manifest read could not run at all, in the wizard's words. */
function unavailableWhyOf(
  why: 'no_cue' | 'invalid_selection' | 'unreadable_folder',
): ManifestUnavailableWhy {
  switch (why) {
    case 'no_cue':
      return 'no-cue';
    case 'invalid_selection':
      return 'invalid-selection';
    case 'unreadable_folder':
      return 'unreadable-folder';
  }
}

/** The manifest half, mapped whole: the typed verdict, or why the read could not run. */
export function manifestReadOf(wire: AddSourceManifest): ManifestRead {
  if ('unavailable' in wire) {
    return { kind: 'unavailable', why: unavailableWhyOf(wire.unavailable.kind) };
  }
  const read: SelectedManifestRead = wire.read;
  switch (read.kind) {
    case 'facts':
      return {
        kind: 'facts',
        facts: { namespace: read.namespace, environments: read.environments },
      };
    case 'missing':
      return { kind: 'missing' };
    case 'no_workload':
      return { kind: 'no-workload' };
    case 'unreadable':
      return { kind: 'unreadable', why: unreadableWhyOf(read.why) };
  }
}

/**
 * The port the owner hands the wizard: real client calls, the owner's ids, the ask's
 * own cancel. Constructing it reads nothing and starts nothing.
 */
export function sourceInspectOf(wires: SourceInspectWires): SourceInspect {
  return (path, remote) => {
    const readId = wires.nextReadId();
    let retired = false;
    const answer = wires
      .addSourceInspect(path, remote, readId)
      .then((read) => ({ git: gitReadOf(read.git), manifest: manifestReadOf(read.manifest) }));
    const cancel = (): void => {
      if (retired) return;
      retired = true;
      wires.readCancel(readId).catch((reason: unknown) => wires.onCancelError(reason));
    };
    return { answer, cancel };
  };
}
