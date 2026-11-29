// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The registration detail's Remove section (WI-1098): the human choices made BEFORE the
// actual Remove review, from the current typed registration facts alone. The section renders
// only where the read's own answer says Found — the row's real `metadata.name` is the exact
// target, and the read's own `apprafter.io/application` value is the only logical group ever
// offered: never a hyphen split of the name, never a workload pick read as a target. A small
// dialog offers exactly this registration (the default) against the whole labelled group, and
// says what each retention arm really does — Argo CD's ordinary cascading cleanup of the
// synced resources, or `--keep-data` retaining the synced workloads and the other synced
// resources — never "database only", never "all data deleted". A legacy unlabelled
// registration gets no group choice at all. Review hands the owner the explicit ask — the
// selected registration, the chosen scope, the retention choice — and nothing else: no
// manifest, no member list, no UIDs, no mutation; the native review and execute stay the sole
// source of actual membership and inventory, and nothing is removed here. Cancel, Esc and
// Back close the dialog and make no request at all. The one review callback is real host
// wiring: with none supplied there is no Remove action to press.
import { type ReactNode, useState } from 'react';
import { Button } from '../../../components/Button';
import { Modal } from '../../../components/Modal';
import { RadioList } from '../../../components/RadioList';

/**
 * The scope a remove was asked for, exactly as the shared selection's own
 * `RemoveScope` carries it (WI-1094) — one exact registration by its Argo CD
 * `metadata.name`, or the whole logical group by its label value. The string is carried
 * as chosen; resolving it against the cluster's facts is the native review's job alone.
 */
export type AppRemoveScope =
  | { readonly scope: 'exact_registration'; readonly registration: string }
  | { readonly scope: 'logical_group'; readonly application: string };

/** The whole hand-off to the owning route's review callback — the selected registration
 *  and the explicit choices, and nothing beside them: no workload pick, no manifest, no
 *  group member list, no UIDs or versions, no mutation. */
export interface AppRemoveAsk {
  /** The registration this page read and named — never a workload of it. */
  readonly registration: string;
  /** The scope the reader chose: exactly this registration, or its whole logical group. */
  readonly scope: AppRemoveScope;
  /** `true` is `--keep-data`: the synced workloads and other synced resources are retained. */
  readonly keepData: boolean;
}

/** The host-owned wiring: the one real review callback the owning route supplies once the
 *  native review port lands. Without it this section is not rendered at all — no dead
 *  Remove action is ever advertised. */
export interface AppRemoveWiring {
  /** Ask for the removal review of exactly this ask. The dialog closes on the hand-off;
   *  what runs the review — and everything it reports — is the owner's. */
  readonly onReview: (ask: AppRemoveAsk) => void;
}

type ScopeChoice = 'exact' | 'group';
type RetentionChoice = 'cleanup' | 'keep';

/** The choices dialog: scope (this registration by default, the group only where a real
 *  label exists), retention (cascading cleanup by default, `--keep-data` spelled out), and
 *  the one Review press that hands the ask over once. */
function AppRemoveDialog({
  registration,
  application,
  onReview,
  onClose,
}: {
  readonly registration: string;
  readonly application: string | null;
  readonly onReview: (ask: AppRemoveAsk) => void;
  readonly onClose: () => void;
}): ReactNode {
  const [scope, setScope] = useState<ScopeChoice>('exact');
  const [retention, setRetention] = useState<RetentionChoice>('cleanup');
  const labelled = application !== null && application.trim() !== '';
  const review = (): void => {
    onReview({
      registration,
      scope:
        labelled && scope === 'group'
          ? { scope: 'logical_group', application }
          : { scope: 'exact_registration', registration },
      keepData: retention === 'keep',
    });
  };
  return (
    <Modal
      title={`Remove ${registration}`}
      width={560}
      onClose={onClose}
      footer={
        <>
          <Button onClick={onClose}>Cancel</Button>
          <Button variant="danger" onClick={review}>
            Review removal
          </Button>
        </>
      }
    >
      <div style={{ display: 'grid', gap: 14 }}>
        <p style={{ margin: 0 }}>
          Choose which registrations to review and whether to keep their synced resources. You’ll
          see the affected registrations before confirming.
        </p>
        {labelled ? (
          <RadioList<ScopeChoice>
            legend="What to remove"
            value={scope}
            onChange={setScope}
            items={[
              {
                value: 'exact',
                ariaLabel: `Only this registration (${registration})`,
                label: 'Only this registration',
                detail: `Exactly ${registration} — this page's own registration, addressed by its name.`,
              },
              {
                value: 'group',
                ariaLabel: `All registrations of application ${application}`,
                label: `The whole application ${application}`,
                detail: `Every registration carrying the application label ${application}. The review names every one it finds before anything is confirmed.`,
              },
            ]}
          />
        ) : (
          <p style={{ margin: 0, color: 'var(--fg-faint)', fontSize: 12 }} role="note">
            This registration carries no application label, so the review can address it only
            exactly, by its own name — there is no logical group to ask for.
          </p>
        )}
        <RadioList<RetentionChoice>
          legend="What happens to the synced resources"
          value={retention}
          onChange={setRetention}
          items={[
            {
              value: 'cleanup',
              ariaLabel: 'Remove the synced resources too (cascading cleanup)',
              label: 'Remove the synced resources too',
              detail: 'Ask Argo CD to clean up the workloads and other resources it synced.',
            },
            {
              value: 'keep',
              ariaLabel: 'Keep the synced resources (--keep-data)',
              label: 'Keep the synced resources (--keep-data)',
              detail:
                'Remove the registration without asking Argo CD to prune its workloads or other synced resources.',
            },
          ]}
        />
      </div>
    </Modal>
  );
}

/** The detail page's Remove section: an honest invite and one real trigger. Shown only for
 *  a found, named registration; the picked workload — whatever this page descended into —
 *  never enters the ask. */
export function AppRemoveSection({
  registration,
  application,
  wiring,
}: {
  readonly registration: string;
  readonly application: string | null;
  readonly wiring: AppRemoveWiring;
}): ReactNode {
  const [open, setOpen] = useState(false);
  const close = (): void => setOpen(false);
  return (
    <section style={{ display: 'grid', gap: 8 }}>
      <h2 style={{ margin: 0, fontSize: 16 }}>Remove</h2>
      <p style={{ margin: 0, color: 'var(--fg-faint)', fontSize: 12 }}>
        Review what will happen to this registration and its synced resources.
      </p>
      <p style={{ margin: 0 }}>
        <Button variant="danger" onClick={() => setOpen(true)}>
          Remove…
        </Button>
      </p>
      {open && (
        <AppRemoveDialog
          registration={registration}
          application={application}
          onReview={(ask) => {
            wiring.onReview(ask);
            close();
          }}
          onClose={close}
        />
      )}
    </section>
  );
}
