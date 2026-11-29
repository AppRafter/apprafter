// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The registration detail's Unpin section (WI-1122): the small entry point that asks for
// the read-only unpin review (WI-1119's native prepare) of exactly ONE workload. The
// subject comes from the read's own facts alone: the page's picked workload, only while
// the read's bundle still carries that name exactly once — a stale or duplicated pick
// hides the section rather than widening to a neighbour or to all — or, with no pick, the
// bundle's exactly-one PLACED workload, offered by its own name; any other unpicked
// bundle asks the reader to pick a workload above and offers no ask of its own. The ask
// carries identities only — the found row's real `metadata.name` and the subject's own
// workload name — never a namespace, an annotation, an old pin value, a manager or a
// manifest; proving the real pin is the native review's job alone. The carried pin facts
// (WI-1120) word the honest state: a measured no-pin offers no ask at all (nothing to
// release), and an unavailable measurement is never read as absence — the ask stays
// available as a check, worded so it never implies a pin can be removed. The one prepare
// callback is real host wiring: with none supplied there is no Unpin section at all — no
// dead action is ever advertised. Nothing here writes and nothing confirms twice: the
// button hands the ask over once, and the native bounded review — not this page — takes
// it from there.
import type { ReactNode } from 'react';
import { Button } from '../../../components/Button';
import type { CrFacts } from '../../../ipc/generated/CrFacts';
import type { SelectedWorkload } from '../../../ipc/generated/SelectedWorkload';
import type { WorkloadRef } from '../../../ipc/generated/WorkloadRef';

/**
 * The whole hand-off to the owning route's prepare callback — the read's own registration
 * and the exact workload, and nothing beside them: no namespace, no annotation, no old
 * pin value, no mutation.
 */
export interface AppUnpinAsk {
  /** The registration this page read — the found row's real `metadata.name`. */
  readonly registration: string;
  /** The subject workload's own name, from the read's own reported bundle. */
  readonly workload: string;
}

/** The host-owned wiring: the one real prepare callback the owning route supplies once
 *  the native unpin prepare port lands. Without it this section is not rendered at all
 *  — no dead Unpin action is ever advertised. */
export interface AppUnpinWiring {
  /** Ask for the read-only unpin review of exactly this ask. What the review reads,
   *  reports and later does is the owner's; the section executes nothing itself. */
  readonly onPrepare: (ask: AppUnpinAsk) => void;
}

/** The carried read's own pin state, as this page can honestly word it: a pin is the
 *  annotation's reference verbatim, a whole CR without the annotation is measured
 *  not-pinned, a malformed annotation and every unmeasured shape (no pin facts on the
 *  read, no CR read at all) stay unavailable — never dressed up either way. */
type PinWords =
  | { readonly kind: 'pinned'; readonly reference: string }
  | { readonly kind: 'not_pinned' }
  | { readonly kind: 'malformed' }
  | { readonly kind: 'unmeasured' };

const pinWords = (cr: CrFacts): PinWords => {
  if (cr.cr !== 'found' || cr.pin === undefined) return { kind: 'unmeasured' };
  switch (cr.pin.pin) {
    case 'pinned':
      return { kind: 'pinned', reference: cr.pin.reference };
    case 'not_pinned':
      return { kind: 'not_pinned' };
    case 'malformed':
      return { kind: 'malformed' };
    default: {
      // Exhaustive over the generated union: a new state fails to compile, never quietly
      // renders as a known one.
      const rest: never = cr.pin;
      return rest;
    }
  }
};

/** The section's subject, from the read's own facts alone: the page's pick, only while
 *  exactly ONE reported workload carries that name (a duplicated name asked by bare name
 *  could name a neighbour); else — with no pick at all — the bundle's exactly-one placed
 *  workload, the only sole choice that is unambiguous. Nothing is ever defaulted to a
 *  neighbour or to all. */
const subjectOf = (
  workloads: readonly WorkloadRef[],
  picked: string | null,
): WorkloadRef | null => {
  if (picked !== null) {
    const matches = workloads.filter((ref) => ref.name === picked);
    return matches.length === 1 ? (matches[0] ?? null) : null;
  }
  if (workloads.length === 1) {
    const sole = workloads[0];
    if (sole !== undefined && sole.namespace !== null) return sole;
  }
  return null;
};

/** The carried child read's CR facts, only where they are this subject's own: a read of
 *  another workload is never worded as this one's pin state. */
const carriedCr = (subject: WorkloadRef, selected: SelectedWorkload): CrFacts | null =>
  selected.selected === 'read' && selected.detail.workload.name === subject.name
    ? selected.detail.cr
    : null;

/** The detail page's Unpin section: the honest pin state and — where a subject exists and
 *  no measured no-pin forbids it — the one real ask. Rendered only for a found, named
 *  registration whose facts report workloads; a stale or duplicated pick hides it rather
 *  than widening. */
export function AppUnpinSection({
  registration,
  workloads,
  picked,
  selected,
  wiring,
}: {
  /** The found row's real `metadata.name` — never the page's address string split apart. */
  readonly registration: string;
  /** The read's own reported workloads, as the typed answer carried them. */
  readonly workloads: readonly WorkloadRef[];
  /** The workload pick this page asked with; `null` is the registration alone. */
  readonly picked: string | null;
  /** The read's carried child arm — the only source of this page's own pin facts. */
  readonly selected: SelectedWorkload;
  readonly wiring: AppUnpinWiring;
}): ReactNode {
  // No reported workloads: there is nothing a pin review could address — no section, not
  // an empty one.
  if (workloads.length === 0) return null;
  const subject = subjectOf(workloads, picked);
  // A pick the current facts no longer carry exactly once is never repaired into
  // anything: the section simply is not there.
  if (picked !== null && subject === null) return null;
  const cr = subject === null ? null : carriedCr(subject, selected);
  const words: PinWords | null = cr === null ? { kind: 'unmeasured' } : pinWords(cr);
  // A measured no-pin is the one state that offers no ask: there is nothing to release,
  // and advertising the control would be a dead action.
  const measuredUnpinned = words?.kind === 'not_pinned';
  const ask = (): void => {
    if (subject === null) return;
    wiring.onPrepare({ registration, workload: subject.name });
  };
  return (
    <section style={{ display: 'grid', gap: 8 }}>
      <h2 style={{ margin: 0, fontSize: 16 }}>Unpin</h2>
      {subject === null ? (
        <p style={{ margin: 0, color: 'var(--fg-faint)', fontSize: 12 }}>
          With no workload picked there is nothing to review: choose a workload above, and this
          section asks for that exact workload’s pin review. Nothing is chosen for you here.
        </p>
      ) : (
        <>
          <p style={{ margin: 0, color: 'var(--fg-faint)', fontSize: 12 }} role="note">
            {words?.kind === 'pinned'
              ? `Workload ${subject.name} is pinned to ${words.reference} — its image-pin annotation, as this page read it.`
              : measuredUnpinned
                ? `The workload CR was read whole and carries no image-pin annotation: ${subject.name} is not pinned. There is nothing to release.`
                : words?.kind === 'malformed'
                  ? 'The CR’s image-pin annotation is not a readable image reference, so this page’s pin facts are unavailable — the review reads the real pin before anything is decided.'
                  : `This page has not measured workload ${subject.name}’s pin — an unavailable measurement is never read as “not pinned”. The review reads the real pin before anything is decided.`}
          </p>
          {!measuredUnpinned && (
            <>
              <p style={{ margin: 0, color: 'var(--fg-faint)', fontSize: 12 }}>
                Asking starts the read-only review. Nothing changes on this page: releasing a pin —
                where one is held — resumes tag following after reconciliation and may roll this one
                workload forward.
              </p>
              <p style={{ margin: 0 }}>
                <Button onClick={ask}>Review the pin…</Button>
              </p>
            </>
          )}
        </>
      )}
    </section>
  );
}
