// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Add form's REAL target-hints port (WI-1163): the delivered IPC client
// (`appAddHints` beside the existing `read_cancel`) adapted onto the flow's one
// ask. Every ask allocates its ReadId from the OWNER's app-unique allocator — the
// tab owner's own ids, never a private counter — and names the route's own target;
// the ask's `cancel` gives the id up through `read_cancel` exactly once. The
// answers are the wire's whole typed shape, unmapped: each half already carries
// its own honest arm (declared/unset/denied/unknown; listed/denied/unknown), so
// nothing here folds an arm into another or invents a fact. The port is
// best-effort BY SHAPE like the read itself: absent or refused hints block
// nothing — the form edits and reviews exactly as before without them.
import type { AddHints } from '../../../ipc/generated/AddHints';
import type { ReadId } from '../../../ipc/generated/ReadId';

/** One ask the flow owns until its answer lands or the ask is retired. */
export interface AddHintsAsk {
  readonly answer: Promise<AddHints>;
  readonly cancel: () => void;
}

/**
 * The owner's target-hints port: asked ONCE per overlay mount, with the route's
 * own target — never per keystroke, never a second allocator. Constructing it
 * reads nothing and starts nothing.
 */
export type AddHintsInspect = (target: string) => AddHintsAsk;

/** The frozen wire methods the adapter rides, plus the owner's id allocator and sink. */
export interface AddHintsWires {
  /** The D6 wire method, as `api.appAddHints` implements it. */
  readonly appAddHints: (target: string, readId: ReadId) => Promise<AddHints>;
  /** The existing `read_cancel`; a retired ask's id is given up through it once. */
  readonly readCancel: (readId: ReadId) => Promise<void>;
  /** The ONE app-unique ReadId allocator the owner carries; no counter is made here. */
  readonly nextReadId: () => ReadId;
  /** Where a refused `read_cancel`'s reason goes, unmodified and unswallowed. */
  readonly onCancelError: (reason: unknown) => void;
}

/**
 * The port the owner hands the flow: real client calls, the owner's ids, the ask's
 * own cancel. The target rides each ask (the route's binding), the answer moves
 * back whole.
 */
export function addHintsOf(wires: AddHintsWires): AddHintsInspect {
  return (target) => {
    const readId = wires.nextReadId();
    let retired = false;
    const answer = wires.appAddHints(target, readId);
    const cancel = (): void => {
      if (retired) return;
      retired = true;
      wires.readCancel(readId).catch((reason: unknown) => wires.onCancelError(reason));
    };
    return { answer, cancel };
  };
}
