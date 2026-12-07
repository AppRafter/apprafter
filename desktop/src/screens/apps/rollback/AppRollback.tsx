// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The registration detail's Rollback section (WI-1113): the human choices made BEFORE any
// rollback review, from the current typed registration facts alone. A small dialog, opened
// only by the real 'Roll back…' control the wiring's presence makes, asks exactly two
// questions and hands the answers to the owner as user intent — nothing executes here.
//
//  (a) Scope: the whole registration (no selected workload — the conservative default), or
//      one workload the read actually reports. A pick this page carried that the current
//      facts no longer report hides the section entirely (WI-1107's restart rule): a stale
//      child selection is never defaulted to, never repaired into, the whole registration.
//      An ABSENT workload inventory still leaves the section up: an explicit
//      whole-registration Git revision is askable without any workload list, and the copy
//      never claims zero workloads for an inventory it does not know.
//  (b) Target: the previous state (the CLI's bare rollback, no `--to` — a separate control
//      whose copy says the native review decides retained image vs Git history), or a
//      specific nonblank revision or canonical sha256 digest typed by the reader. A blank
//      explicit field is nothing at all — it is never re-read as “previous”. The one
//      syntactic classification the form owns mirrors the CLI's: `sha256:<64 hex>` is an
//      image pin; a colon is not valid in a Git revision. Whether the cluster can
//      honour the value stays the native review's job.
//
// The two invalid combinations are refused in their own words and never silently repaired:
// a Git revision beside a selected workload is a scope widening (it moves the
// registration's targetRevision, so every workload moves), and a digest on a
// whole-registration ask has no unambiguous workload to pin unless the bundle is exactly
// one. Clearing the workload or the value to make the choice pass is exactly what this
// dialog must not do. The emitted ask carries identities only — the registration's real
// `metadata.name`, the chosen workload's own name from the read's bundle, and the target —
// never a namespace, never a member list, never a computed image reference. Cancel, Esc
// and Close make no request at all. The one review callback is real host wiring: with none
// supplied there is no Rollback section at all — no dead action is ever advertised.
import { type ReactNode, useState } from 'react';
import { Button } from '../../../components/Button';
import { ClockCounterClockwiseIcon } from '../../../components/icons';
import { Modal } from '../../../components/Modal';
import { RadioList } from '../../../components/RadioList';
import { TextField } from '../../../components/TextField';
import type { WorkloadRef } from '../../../ipc/generated/WorkloadRef';

/**
 * The scope a rollback review was asked for: the registration's whole bundle (no workload
 * selected — the only shape an absent inventory can ask for), or exactly one workload of
 * it by the read's own workload name. The strings are carried as chosen; resolving them
 * against the cluster's facts is the native review's job alone.
 */
export type AppRollbackScope =
  | { readonly scope: 'registration' }
  | { readonly scope: 'workload'; readonly workload: string };

/**
 * The target a rollback review was asked for: the previous state (the CLI's bare rollback
 * — the native review decides retained image vs Git history), or an explicit nonblank
 * value as the reader typed it (trimmed). A Git revision changes the registration's
 * `targetRevision`; a canonical sha256 digest pins one workload's image until Unpin —
 * classifying which is the native review's syntactic call, never a rewrite of the value.
 */
export type AppRollbackTarget =
  | { readonly to: 'previous' }
  | { readonly to: 'explicit'; readonly value: string };

/** The whole hand-off to the owning route's review callback — the read's own registration,
 *  the explicit scope and target, and nothing beside them: no namespace, no workload
 *  member list, no computed image reference, no mutation. */
export interface AppRollbackAsk {
  /** The registration this page read — the found row's real `metadata.name`. */
  readonly registration: string;
  /** The scope the reader chose: the whole registration, or one reported workload. */
  readonly scope: AppRollbackScope;
  /** The target the reader chose: the previous state, or an explicit nonblank value. */
  readonly target: AppRollbackTarget;
}

/** The host-owned wiring: the one real review callback the owning route supplies once the
 *  native rollback port lands. Without it this section is not rendered at all — no dead
 *  Rollback action is ever advertised. */
export interface AppRollbackWiring {
  /** Ask for the rollback review of exactly this ask. What runs the review — and
   *  everything it reports — is the owner's; the dialog executes nothing itself. */
  readonly onReview: (ask: AppRollbackAsk) => void;
}

/** The one syntactic classification the form owns — the CLI's classify shape decision,
 *  a canonical digest is an image target. A malformed digest or other colon-bearing
 *  text cannot be a Git revision. A blank value is never “previous”. */
const CANONICAL_DIGEST = /^sha256:[0-9a-f]{64}$/;
type ExplicitKind = 'digest' | 'revision' | 'invalid';
const explicitKind = (value: string): ExplicitKind | null => {
  const trimmed = value.trim();
  if (trimmed === '') return null;
  if (CANONICAL_DIGEST.test(trimmed)) return 'digest';
  return trimmed.includes(':') ? 'invalid' : 'revision';
};

const WORKLOAD_PREFIX = 'workload:';
type ScopeChoice = 'registration' | `${typeof WORKLOAD_PREFIX}${string}`;
type TargetChoice = 'previous' | 'explicit';

/** Why the dialog's Review is held, each in its own words — a held button plus its note is
 *  the honest refusal; silently clearing the reader's choice is never one of the arms. */
type Refusal = 'stale-workload' | 'revision-workload' | 'digest-unplaced' | null;

/** The choices dialog: scope (the whole registration by default, one reported workload
 *  beside it), target (previous by default, an explicit nonblank value beside it), and the
 *  one Review press that hands the ask over once. */
function AppRollbackDialog({
  registration,
  workloads,
  initialValue,
  onReview,
  onClose,
}: {
  readonly registration: string;
  readonly workloads: readonly WorkloadRef[];
  readonly initialValue?: string | undefined;
  readonly onReview: (ask: AppRollbackAsk) => void;
  readonly onClose: () => void;
}): ReactNode {
  const [scope, setScope] = useState<ScopeChoice>('registration');
  const [target, setTarget] = useState<TargetChoice>(
    initialValue !== undefined && initialValue !== '' ? 'explicit' : 'previous',
  );
  const [value, setValue] = useState(initialValue ?? '');
  const askedWorkload = scope.startsWith(WORKLOAD_PREFIX)
    ? scope.slice(WORKLOAD_PREFIX.length)
    : null;
  // A workload ask stands only while the read's own bundle still carries that name: the
  // current facts, not the choice made a moment ago, decide what the ask can name.
  const heldWorkload =
    askedWorkload !== null && workloads.some((ref) => ref.name === askedWorkload)
      ? askedWorkload
      : null;
  const kind = target === 'explicit' ? explicitKind(value) : null;
  const refusal: Refusal =
    askedWorkload !== null && heldWorkload === null
      ? 'stale-workload'
      : kind === 'revision' && heldWorkload !== null
        ? 'revision-workload'
        : kind === 'digest' && heldWorkload === null && workloads.length !== 1
          ? 'digest-unplaced'
          : null;
  const submittable =
    refusal === null && (target === 'previous' || kind === 'digest' || kind === 'revision');
  const review = (): void => {
    if (!submittable) return;
    onReview({
      registration,
      scope:
        heldWorkload === null
          ? { scope: 'registration' }
          : { scope: 'workload', workload: heldWorkload },
      target: target === 'previous' ? { to: 'previous' } : { to: 'explicit', value: value.trim() },
    });
  };
  return (
    <Modal
      title={`Roll back ${registration}`}
      width={560}
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose}>Cancel</Button>
          <Button disabled={!submittable} onClick={review}>
            Review rollback
          </Button>
        </>
      }
    >
      <div style={{ display: 'grid', gap: 14 }}>
        <p style={{ margin: 0 }}>
          Choose what rolls back and to what. Nothing is changed here — the review names the exact
          change before anything is confirmed.
        </p>
        {workloads.length === 0 && (
          <p style={{ margin: 0, color: 'var(--fg-faint)', fontSize: 12 }} role="note">
            The read reported no workload inventory for this registration, so there is no workload
            to select: the ask can only address the whole registration.
          </p>
        )}
        <RadioList<ScopeChoice>
          legend="What to roll back"
          value={scope}
          onChange={setScope}
          items={[
            {
              value: 'registration',
              ariaLabel: `The whole registration (${registration})`,
              label: 'The whole registration',
              detail:
                'The registration this page read, addressed by its own name — no workload selected.',
            },
            ...workloads.map((ref) => ({
              value: `${WORKLOAD_PREFIX}${ref.name}` as ScopeChoice,
              ariaLabel: `Only workload ${ref.name}`,
              label: `Workload ${ref.name}`,
              detail: `Exactly workload ${ref.name} of ${registration}.`,
            })),
          ]}
        />
        <RadioList<TargetChoice>
          legend="What to roll back to"
          value={target}
          onChange={setTarget}
          items={[
            {
              value: 'previous',
              ariaLabel: 'The previous state (no revision given)',
              label: 'The previous state',
              detail:
                'No revision is sent. The native review decides what “previous” is here: the retained image digest, where one is held, otherwise the previous entry of the Git history.',
            },
            {
              value: 'explicit',
              ariaLabel: 'A specific revision or image digest',
              label: 'A specific revision or image digest',
              detail:
                'A Git revision (commit, tag or branch) changes the registration’s targetRevision — every workload in the bundle moves. A canonical sha256 digest pins one workload’s image, and it stops following its tag until Unpin.',
              expanded: (
                <TextField
                  label="Revision or digest"
                  value={value}
                  onChange={setValue}
                  hint="For example v1.2.3, a commit SHA, or sha256:… with 64 hex digits."
                />
              ),
            },
          ]}
        />
        {target === 'explicit' && kind === null && (
          <p style={{ margin: 0, color: 'var(--fg-faint)', fontSize: 12 }} role="note">
            Type a revision or a canonical sha256 digest to ask for it — an empty field asks for
            nothing, and it is never read as the previous state.
          </p>
        )}
        {kind === 'invalid' && (
          <p style={{ margin: 0 }} role="note">
            Use sha256: followed by 64 lowercase hex digits for an image digest. A Git revision
            cannot contain a colon.
          </p>
        )}
        {refusal === 'stale-workload' && (
          <p style={{ margin: 0, color: 'var(--fg-faint)', fontSize: 12 }} role="note">
            The chosen workload is no longer among the read’s reported workloads — submitting now
            would silently widen the ask to the whole registration, so nothing is sent.
          </p>
        )}
        {refusal === 'revision-workload' && (
          <p style={{ margin: 0, color: 'var(--fg-faint)', fontSize: 12 }} role="note">
            A Git revision changes {registration}’s targetRevision, which moves every workload it
            deploys — it cannot be asked for workload “{heldWorkload}” alone. Ask for the whole
            registration, or pin this workload with a canonical sha256 digest instead.
          </p>
        )}
        {refusal === 'digest-unplaced' && (
          <p style={{ margin: 0, color: 'var(--fg-faint)', fontSize: 12 }} role="note">
            A digest pins exactly one workload, so a whole-registration ask cannot carry it
            unambiguously: select the workload to pin, or ask for the previous state or a Git
            revision, which are the whole-registration targets.
          </p>
        )}
      </div>
    </Modal>
  );
}

/** The detail page's Rollback section: an honest invite and one real trigger. Shown for a
 *  found, named registration whatever its inventory — a Git revision needs no workload
 *  list — but not where the page's pick is stale: a child selection the read has stopped
 *  reporting is never widened to the whole registration here. */
export function AppRollbackSection({
  registration,
  workloads,
  picked,
  wiring,
  prefillValue = null,
  onClearPrefill,
}: {
  /** The found row's real `metadata.name` — never the page's address string split apart. */
  readonly registration: string;
  /** The read's own reported workloads, as the typed answer carried them. */
  readonly workloads: readonly WorkloadRef[];
  /** The workload pick this page asked with; `null` is the registration alone. */
  readonly picked: string | null;
  readonly wiring: AppRollbackWiring;
  /** Optional explicit revision prefilled from History tab row action. */
  readonly prefillValue?: string | null;
  readonly onClearPrefill?: () => void;
}): ReactNode {
  const [open, setOpen] = useState(false);
  // The pick is a usable choice only while the current facts still carry it. A pick the
  // read has stopped reporting is never defaulted to the whole registration: the section
  // simply is not there (WI-1107's restart rule).
  const held = picked !== null && workloads.some((ref) => ref.name === picked) ? picked : null;
  if (picked !== null && held === null) return null;
  const dialogOpen = open || prefillValue !== null;
  const close = (): void => {
    setOpen(false);
    onClearPrefill?.();
  };
  return (
    <>
      <Button
        size={28}
        icon={ClockCounterClockwiseIcon}
        onClick={() => setOpen(true)}
        title="Ask for a rollback review to the previous state, a Git revision, or an image digest"
      >
        Roll back…
      </Button>
      {dialogOpen && (
        <AppRollbackDialog
          registration={registration}
          workloads={workloads}
          initialValue={prefillValue ?? undefined}
          onReview={(ask) => {
            wiring.onReview(ask);
            close();
          }}
          onClose={close}
        />
      )}
    </>
  );
}
