// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Add wizard's REAL local-scaffold port (WI-1091): the delivered IPC client
// (WI-1089's `addScaffoldSuggest` beside `addScaffoldPrepare`) adapted onto the Generate
// modal's owned asks. Every ask allocates its ReadId from the OWNER's app-unique allocator
// — the tab owner's own ids, never a private counter, exactly as `adapter.ts` does for the
// inspection — and the ask's own `cancel` gives the id up through `read_cancel` exactly
// once: the modal calls it when the ask stops being current (a newer ask, the modal or the
// whole overlay going), and a refused cancel is routed to the owner's sink unmodified and
// unswallowed. Both wire methods answer about a folder, never a cluster, and both hold
// nothing the page did not ask for: the plan's payload stays in Rust, only the typed
// review and the held `PlanView` cross.
import type { LocalScaffoldArgs } from '../../../ipc/generated/LocalScaffoldArgs';
import type { LocalScaffoldPlanned } from '../../../ipc/generated/LocalScaffoldPlanned';
import type { LocalScaffoldSuggestions } from '../../../ipc/generated/LocalScaffoldSuggestions';
import type { ReadId } from '../../../ipc/generated/ReadId';

/** The frozen D6Api scaffold methods the port rides, plus the owner's id allocator and sink. */
export interface ScaffoldWires {
  /** The D6 wire method, as `api.addScaffoldSuggest` implements it. */
  readonly addScaffoldSuggest: (
    folder: string,
    readId: ReadId,
  ) => Promise<LocalScaffoldSuggestions>;
  /** The D6 wire method, as `api.addScaffoldPrepare` implements it. */
  readonly addScaffoldPrepare: (
    args: LocalScaffoldArgs,
    readId: ReadId,
  ) => Promise<LocalScaffoldPlanned>;
  /** The existing `read_cancel`; a retired ask's id is given up through it once. */
  readonly readCancel: (readId: ReadId) => Promise<void>;
  /** The ONE app-unique ReadId allocator the owner carries; no counter is made here. */
  readonly nextReadId: () => ReadId;
  /** Where a refused `read_cancel`'s reason goes, unmodified and unswallowed. */
  readonly onCancelError: (reason: unknown) => void;
}

/**
 * One ask the modal owns until its answer lands or the ask is retired — the same shape the
 * wizard's `SourceInspectAsk` has. `cancel` is the port's own cancellation: the modal calls
 * it when the ask stops being current, and the port gives the native read's id up through
 * the owner's `read_cancel`. A late answer of a cancelled ask is dropped whole by the
 * modal's own guards; the cancel itself never rejects into the ask.
 */
export interface ScaffoldAsk<T> {
  readonly answer: Promise<T>;
  readonly cancel: () => void;
}

function askOf<T>(wires: ScaffoldWires, run: (readId: ReadId) => Promise<T>): ScaffoldAsk<T> {
  const readId = wires.nextReadId();
  let retired = false;
  const answer = run(readId);
  const cancel = (): void => {
    if (retired) return;
    retired = true;
    wires.readCancel(readId).catch((reason: unknown) => wires.onCancelError(reason));
  };
  return { answer, cancel };
}

/**
 * The port the modal hands its asks through: real client calls, the owner's ids, the ask's
 * own cancel. Constructing them reads nothing and starts nothing.
 */
export const scaffoldSuggestOf =
  (wires: ScaffoldWires) =>
  (folder: string): ScaffoldAsk<LocalScaffoldSuggestions> =>
    askOf(wires, (readId) => wires.addScaffoldSuggest(folder, readId));

export const scaffoldPrepareOf =
  (wires: ScaffoldWires) =>
  (args: LocalScaffoldArgs): ScaffoldAsk<LocalScaffoldPlanned> =>
    askOf(wires, (readId) => wires.addScaffoldPrepare(args, readId));
