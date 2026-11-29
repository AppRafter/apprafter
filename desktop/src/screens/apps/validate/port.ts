// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The standalone Validate panel's REAL read port (WI-1132): the delivered IPC client
// (WI-1131's `appValidate` beside the existing `read_cancel`) as the one capability the
// hosts hand the panel. Every ask allocates its ReadId from the OWNER's app-unique
// allocator — the tab owner's ids on the Applications route, the window's one allocator
// on the Targets route — never a private counter — and carries the explicitly selected
// folder or `.cue` file as the whole ask (no target, no remote, no manifest body). The
// ask's own `cancel` gives the id up through `read_cancel` exactly once; the panel calls
// it when the ask stops being current (a path edit, a newer ask, the panel closing, the
// scope ending), and a refused cancel is routed to the owner's sink unmodified and
// unswallowed, never silently eaten.
import type { ReadId } from '../../../ipc/generated/ReadId';
import type { SelectedValidation } from '../../../ipc/generated/SelectedValidation';

/** The frozen D6Api methods the panel rides, plus the owner's id allocator and sink. */
export interface ValidateWires {
  /** The D6 wire method, as `api.appValidate` implements it. */
  readonly appValidate: (path: string, readId: ReadId) => Promise<SelectedValidation>;
  /** The existing `read_cancel`; a retired ask's id is given up through it once. */
  readonly readCancel: (readId: ReadId) => Promise<void>;
  /** The ONE app-unique ReadId allocator the owner carries; no counter is made here. */
  readonly nextReadId: () => ReadId;
  /** Where a refused `read_cancel`'s reason goes, unmodified and unswallowed. */
  readonly onCancelError: (reason: unknown) => void;
}

/**
 * One ask the panel owns until its answer lands or the ask is retired — the same shape
 * the wizard's `SourceInspectAsk` has. `cancel` is the port's own cancellation: the panel
 * calls it when the ask stops being current, and the port gives the native read's id up
 * through the owner's `read_cancel`. A late answer of a retired ask is dropped whole by
 * the panel's own identity guard; the cancel itself never rejects into the panel.
 */
export interface ValidateAsk {
  readonly answer: Promise<SelectedValidation>;
  readonly cancel: () => void;
}

/**
 * The port the owner hands the panel: real client calls, the owner's ids, the ask's own
 * cancel. Constructing it reads nothing and starts nothing.
 */
export const validateAskOf =
  (wires: ValidateWires) =>
  (path: string): ValidateAsk => {
    const readId = wires.nextReadId();
    let retired = false;
    const answer = wires.appValidate(path, readId);
    const cancel = (): void => {
      if (retired) return;
      retired = true;
      wires.readCancel(readId).catch((reason: unknown) => wires.onCancelError(reason));
    };
    return { answer, cancel };
  };
