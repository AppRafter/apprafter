// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The standalone Scaffold door's REAL local port (WI-1135): the delivered IPC client —
// `addScaffoldSuggest` (the shared detection beside the closed registry, WI-1089) beside
// `scaffoldPrepare` (the STANDALONE held prepare, WI-1134) — adapted onto the panel's owned
// asks, the same discipline as the Add wizard's `add/scaffold.ts`: every ask allocates its
// ReadId from the OWNER's app-unique allocator (the window's own ids, never a private
// counter), and the ask's own `cancel` gives the id up through `read_cancel` exactly once.
// Both wire methods answer about a folder, never a cluster, and neither carries a write:
// the plan's payload stays in Rust, only the typed review and the held `PlanView` cross.
import type { LocalScaffoldSuggestions } from '../../../ipc/generated/LocalScaffoldSuggestions';
import type { ReadId } from '../../../ipc/generated/ReadId';
import type { StandaloneScaffoldArgs } from '../../../ipc/generated/StandaloneScaffoldArgs';
import type { StandaloneScaffoldPlanned } from '../../../ipc/generated/StandaloneScaffoldPlanned';

/**
 * The frozen D6Api scaffold methods the standalone panel rides, plus the owner's id
 * allocator and sink — the same shape the Add wizard's `ScaffoldWires` holds, with the
 * STANDALONE prepare in the prepare seat (`scaffold_prepare`, intent included).
 */
export interface ScaffoldWires {
  /** The D6 wire method, as `api.addScaffoldSuggest` implements it. */
  readonly addScaffoldSuggest: (
    folder: string,
    readId: ReadId,
  ) => Promise<LocalScaffoldSuggestions>;
  /** The D6 wire method, as `api.scaffoldPrepare` implements it. */
  readonly scaffoldPrepare: (
    args: StandaloneScaffoldArgs,
    readId: ReadId,
  ) => Promise<StandaloneScaffoldPlanned>;
  /** The existing `read_cancel`; a retired ask's id is given up through it once. */
  readonly readCancel: (readId: ReadId) => Promise<void>;
  /** The ONE app-unique ReadId allocator the owner carries; no counter is made here. */
  readonly nextReadId: () => ReadId;
  /** Where a refused `read_cancel`'s reason goes, unmodified and unswallowed. */
  readonly onCancelError: (reason: unknown) => void;
}

/**
 * One ask the panel owns until its answer lands or the ask is retired — the same shape the
 * Add wizard's asks have. `cancel` is the port's own cancellation: the panel calls it when
 * the ask stops being current (a newer ask, the panel or the whole overlay going), and the
 * port gives the native read's id up through the owner's `read_cancel` exactly once. A late
 * answer of a cancelled ask is dropped whole by the panel's own guards; the cancel itself
 * never rejects into the ask.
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
 * The port the panel hands its detection ask through: a real client call, the owner's id,
 * the ask's own cancel. Constructing it reads nothing and starts nothing.
 */
export const scaffoldSuggestOf =
  (wires: ScaffoldWires) =>
  (folder: string): ScaffoldAsk<LocalScaffoldSuggestions> =>
    askOf(wires, (readId) => wires.addScaffoldSuggest(folder, readId));

/** The port the panel hands its STANDALONE prepare ask through, intent included. */
export const scaffoldPrepareOf =
  (wires: ScaffoldWires) =>
  (args: StandaloneScaffoldArgs): ScaffoldAsk<StandaloneScaffoldPlanned> =>
    askOf(wires, (readId) => wires.scaffoldPrepare(args, readId));
