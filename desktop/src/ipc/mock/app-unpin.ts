// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Unpin wire's mock half (WI-1123): the strict validation boundary
// beside the demo's own pin facts, kept out of d5.ts. The parser mirrors
// Rust's serde exactly — the form's three choices only, unknown fields
// refused, every choice REQUIRED: an omitted or null workload is a refused
// argument, and a blank one parses only to be the resolution's own typed
// refusal (never a defaulted sole pick).
//
// The answer resolves the pin state the CALLER wires — the install's own
// live facts, keyed by exact target + namespace + workload and read through
// one accessor, so the unpin and the WI-1120 status readback always see the
// same truth. The three measured states stay distinct, as the review's own
// contract does: a PINNED fact reviews the REAL release — ONE bounded plan
// whose run re-resolves the fact at ITS OWN door, so a second prepared
// handle whose pin another confirmed run already released answers the
// measured `already_unpinned` receipt, never a second release —; a measured
// NOT-PINNED fact answers the `already_unpinned` no-op — no plan, no
// handle, nothing runnable —; and UNMEASURED data (no recorded CR fact, a
// malformed annotation) is never proof of a no-pin: the typed
// `unresolvable_pin_ownership` refusal, fail closed. Every receipt is the
// generated `UnpinExecuted` shape and every refusal the generated
// `NoUnpinPlan` — no `at`, no claim that the annotation disappeared or the
// images rolled forward.
import type { AppUnpinForm } from '../generated/AppUnpinForm';
import type { NoUnpinPlan } from '../generated/NoUnpinPlan';
import type { PlanView } from '../generated/PlanView';
import type { UnpinExecuted } from '../generated/UnpinExecuted';
import type { WorkloadRef } from '../generated/WorkloadRef';

/** The review a ready answer holds, as `registerPlan` takes it. */
type Review = Omit<PlanView, 'opId' | 'expiresAtMs' | 'gesture'>;

/** One workload's measured pinned fact, as the live state records it. */
export interface DemoPin {
  /** The pin annotation's reference, verbatim. */
  readonly reference: string;
  /** The tag the workload resumes following once unpinned, when recorded. */
  readonly tag: string | null;
}

/**
 * The pin state a resolver answers, in the review's own three measured
 * states: pinned (with its reference), measured not-pinned, or unmeasured —
 * missing or malformed data, which is never read as a no-pin.
 */
export type PinFact =
  | { readonly measured: 'pinned'; readonly pin: DemoPin }
  | { readonly measured: 'not_pinned' }
  | { readonly measured: 'unmeasured' };

/** Reads one exactly-addressed workload's live pin fact. */
export type PinOf = (target: string, namespace: string, workload: string) => PinFact;

/** Releases one exactly-addressed workload's pin in the live state. */
export type Release = (target: string, namespace: string, workload: string) => void;

/**
 * The Unpin wire (WI-1123), the validation boundary as Rust's serde is:
 * the three user-facing choices only — an unknown field is refused
 * (`deny_unknown_fields`), and every choice is REQUIRED, never defaulted.
 * The workload present must be a string: a null child is a refused
 * argument, not an absent one, and a blank one is the RESOLUTION's typed
 * refusal (`unknown_workload` as typed), never a default made here.
 */
export const appUnpinArgsOf = (args: unknown): { args: AppUnpinForm } | { invalid: string } => {
  const a = (args ?? {}) as { args?: unknown };
  if (typeof a.args !== 'object' || a.args === null) {
    return { invalid: 'invalid args "args": the unpin form is required' };
  }
  const f = a.args as Record<string, unknown>;
  const extra = Object.keys(f).filter(
    (key) => !['target', 'registration', 'workload'].includes(key),
  );
  if (extra.length > 0) {
    return { invalid: `invalid args "args.${extra[0]}": an unknown field` };
  }
  if (typeof f.target !== 'string' || f.target.length === 0) {
    return { invalid: 'invalid args "args.target": a named target is required' };
  }
  if (typeof f.registration !== 'string' || f.registration.length === 0) {
    return {
      invalid: 'invalid args "args.registration": the selected registration is required',
    };
  }
  if (typeof f.workload !== 'string') {
    return { invalid: 'invalid args "args.workload": the workload name is required' };
  }
  return { args: { target: f.target, registration: f.registration, workload: f.workload } };
};

/** The typed `unknown_workload` refusal, over the generated shape. */
const unknownWorkload = (asked: string, available: string[]): NoUnpinPlan => ({
  why: 'unknown_workload',
  asked,
  available,
});

/**
 * The resolved answer for a well-formed form over the wired pin facts: a
 * typed refusal holding NOTHING, the measured `already_unpinned` no-op
 * holding NOTHING, or the bounded review and its ONE confirmed run — whose
 * body re-resolves the fact at its own door (a handle whose pin another
 * confirmed run released answers the honest `already_unpinned`, never a
 * second release) before the generated receipt is answered.
 */
export const appUnpinAnswer = (
  form: AppUnpinForm,
  tracked: readonly WorkloadRef[],
  pinOf: PinOf,
  release: Release,
):
  | { prepare: 'refused'; why: NoUnpinPlan }
  | { prepare: 'already_unpinned'; workload: string; namespace: string }
  | { prepare: 'ready'; review: Review; run: () => { result: UnpinExecuted } } => {
  const place = tracked.find((row) => row.name === form.workload);
  if (place === undefined) {
    return {
      prepare: 'refused',
      why: unknownWorkload(
        form.workload,
        tracked.map((row) => row.name),
      ),
    };
  }
  if (place.namespace === null) {
    // A workload nothing places is refused before anything is read — a
    // defaulted namespace would point the release at whatever shares the
    // name, never invented here.
    return {
      prepare: 'refused',
      why: { why: 'unplaceable_workload', workload: form.workload },
    };
  }
  const pin = pinOf(form.target, place.namespace, form.workload);
  if (pin.measured === 'unmeasured') {
    // Missing or malformed data is not proof of a no-pin: unmeasured
    // ownership fails closed, holding nothing.
    return {
      prepare: 'refused',
      why: { why: 'unresolvable_pin_ownership', workload: form.workload },
    };
  }
  if (pin.measured === 'not_pinned') {
    // The measured no-op: the CR carries no pin, there is nothing to
    // release, and NO plan exists — no handle, nothing runnable.
    return {
      prepare: 'already_unpinned',
      workload: form.workload,
      namespace: place.namespace,
    };
  }
  const namespace = place.namespace;
  const releases =
    pin.pin.tag === null
      ? 'releases the pin to follow its recorded tag again'
      : `releases the pin to follow ${pin.pin.tag} again`;
  return {
    prepare: 'ready',
    review: {
      class: 'bounded',
      title: `Un-pin workload '${form.workload}' of application '${form.registration}'`,
      target: form.target,
      changes: [
        {
          kind: 'Application',
          object: form.workload,
          action: 'update' as const,
          detail: `namespace ${namespace} — held at ${pin.pin.reference}; ${releases} — may roll forward to whatever that now points at, within one reconcile`,
        },
      ],
    },
    run: () => {
      // The fact, re-resolved at the run's own door: a handle held beside
      // another confirmed release finds its pin already gone and answers
      // the honest receipt, never a second release.
      const now = pinOf(form.target, namespace, form.workload);
      let result: UnpinExecuted;
      if (now.measured === 'pinned') {
        release(form.target, namespace, form.workload);
        result = {
          unpin: 'released',
          application: form.registration,
          workload: form.workload,
          namespace,
          release: { release: 'requested' },
        };
      } else if (now.measured === 'not_pinned') {
        result = {
          unpin: 'already_unpinned',
          application: form.registration,
          workload: form.workload,
          namespace,
        };
      } else {
        result = {
          unpin: 'refused',
          why: {
            refused: 'review_refused',
            why: { why: 'unresolvable_pin_ownership', workload: form.workload },
          },
        };
      }
      return { result };
    },
  };
};
