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
import { AlertCallout } from '../../../components/AlertCallout';
import { Button } from '../../../components/Button';
import { PushPinIcon, PushPinSlashIcon } from '../../../components/icons';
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

/** Header button for unmeasured or malformed pin checks (when a pinned digest is measured,
 *  the AlertCallout banner carries the trigger instead so it stands out immediately). */
export function AppUnpinAction({
  registration,
  workloads,
  picked,
  selected,
  wiring,
}: {
  readonly registration: string;
  readonly workloads: readonly WorkloadRef[];
  readonly picked: string | null;
  readonly selected: SelectedWorkload;
  readonly wiring: AppUnpinWiring;
}): ReactNode {
  if (workloads.length === 0) return null;
  const subject = subjectOf(workloads, picked);
  if (subject === null) return null;
  const cr = carriedCr(subject, selected);
  const words: PinWords = cr === null ? { kind: 'unmeasured' } : pinWords(cr);
  if (words.kind === 'not_pinned' || words.kind === 'pinned') return null;
  const title =
    words.kind === 'malformed'
      ? 'CR image-pin annotation is malformed — review the real pin on the cluster'
      : `Pin state not yet measured for ${subject.name} — ask for read-only pin review`;
  return (
    <Button
      size={28}
      icon={PushPinSlashIcon}
      title={title}
      onClick={() => wiring.onPrepare({ registration, workload: subject.name })}
    >
      Review the pin…
    </Button>
  );
}

/** Warning callout shown below the summary strip when a workload CR carries a measured
 *  rollback pin digest. Never advertises an unpin action when no subject or measured no-pin. */
export function AppUnpinBanner({
  registration,
  workloads,
  picked,
  selected,
  wiring,
}: {
  readonly registration: string;
  readonly workloads: readonly WorkloadRef[];
  readonly picked: string | null;
  readonly selected: SelectedWorkload;
  readonly wiring: AppUnpinWiring;
}): ReactNode {
  if (workloads.length === 0) return null;
  const subject = subjectOf(workloads, picked);
  if (subject === null) return null;
  const cr = carriedCr(subject, selected);
  const words: PinWords = cr === null ? { kind: 'unmeasured' } : pinWords(cr);
  if (words.kind !== 'pinned') return null;
  return (
    <AlertCallout
      tone="warn"
      icon={PushPinIcon}
      title={`Pinned to ${words.reference}`}
      actions={
        <Button
          size={26}
          icon={PushPinSlashIcon}
          onClick={() => wiring.onPrepare({ registration, workload: subject.name })}
        >
          Review the pin…
        </Button>
      }
    >
      <p>
        Workload <span className="mono">{subject.name}</span> stops following its tag until unpinned
        — releasing resumes tag following and may roll this one workload forward.
      </p>
    </AlertCallout>
  );
}

/** Compatibility wrapper combining banner or action for direct standalone callers. */
export function AppUnpinSection(props: {
  readonly registration: string;
  readonly workloads: readonly WorkloadRef[];
  readonly picked: string | null;
  readonly selected: SelectedWorkload;
  readonly wiring: AppUnpinWiring;
}): ReactNode {
  if (props.workloads.length === 0) return null;
  const subject = subjectOf(props.workloads, props.picked);
  if (props.picked !== null && subject === null) return null;
  return (
    <>
      <AppUnpinBanner {...props} />
      <AppUnpinAction {...props} />
    </>
  );
}
