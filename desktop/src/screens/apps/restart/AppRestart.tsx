// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The registration detail's Restart section (WI-1107): the explicit restart choices made
// BEFORE any review, from the current typed registration facts alone. Every ask names the
// read's own registration (`metadata.name`) and — for a picked workload — that exact
// workload name from the read's own bundle list; nothing is ever derived from the
// registration's name string, and a pick the current facts no longer carry is never
// defaulted to the whole bundle: the section simply is not there. A single-workload bundle
// gets exactly one unambiguous action (the pick's own ask when it is picked, the bundle ask
// otherwise) — never a one/every pair that says the same thing twice. The buttons ask for
// the bounded review and nothing else: no namespace, no uid, no replica count, no target;
// the host later attaches its selected target, and nothing restarts from this page. The one
// review callback is real host wiring: with none supplied there is no Restart section at all
// — no dead action is ever advertised.
import type { ReactNode } from 'react';
import { Button } from '../../../components/Button';
import type { WorkloadRef } from '../../../ipc/generated/WorkloadRef';

/**
 * The scope a restart review was asked for: exactly one workload of this registration by
 * the read's own workload name, or the registration's whole reported bundle. The name is
 * carried as chosen; resolving it against the cluster's facts is the native review's job
 * alone.
 */
export type AppRestartScope =
  | { readonly scope: 'one'; readonly workload: string }
  | { readonly scope: 'every' };

/** The whole hand-off to the owning route's review callback — the read's own registration
 *  and the explicit scope, and nothing beside them: no namespace, no uid, no replicas, no
 *  mutation. */
export interface AppRestartAsk {
  /** The registration this page read — the found row's real `metadata.name`. */
  readonly registration: string;
  /** The scope the reader chose: exactly one reported workload, or the whole bundle. */
  readonly scope: AppRestartScope;
}

/** The host-owned wiring: the one real review callback the owning route supplies once the
 *  native restart port lands. Without it this section is not rendered at all — no dead
 *  Restart action is ever advertised. */
export interface AppRestartWiring {
  /** Ask for the restart review of exactly this ask. What runs the review — and everything
   *  it reports — is the owner's; the button executes nothing itself. */
  readonly onReview: (ask: AppRestartAsk) => void;
}

/** The detail page's Restart section: an honest invite and the explicit asks. Rendered only
 *  where the read found a named registration whose facts report usable workloads and carry
 *  the pick (or none was made); a stale pick hides the section rather than widening. */
export function AppRestartSection({
  registration,
  workloads,
  picked,
  wiring,
}: {
  /** The found row's real `metadata.name` — never the page's address string split apart. */
  readonly registration: string;
  /** The read's own reported workloads, as the typed answer carried them. */
  readonly workloads: readonly WorkloadRef[];
  /** The workload pick this page asked with; `null` is the registration alone. */
  readonly picked: string | null;
  readonly wiring: AppRestartWiring;
}): ReactNode {
  // No usable workloads reported: there is nothing a restart could address, so there is no
  // section — not an empty one, not a disabled one.
  if (workloads.length === 0) return null;
  // The pick is the ask only while the current facts still carry it. A pick the read has
  // stopped reporting (a stale selection) is never defaulted to the whole bundle.
  const chosen = picked !== null && workloads.some((ref) => ref.name === picked) ? picked : null;
  if (picked !== null && chosen === null) return null;
  const single = workloads.length === 1;
  const askEvery = (): void => wiring.onReview({ registration, scope: { scope: 'every' } });
  return (
    <section style={{ display: 'grid', gap: 8 }}>
      <h2 style={{ margin: 0, fontSize: 16 }}>Restart</h2>
      <p style={{ margin: 0, color: 'var(--fg-faint)', fontSize: 12 }}>
        {chosen !== null
          ? single
            ? 'Ask for a restart review of this workload. Nothing restarts here — the review names the rollout first.'
            : 'Ask for a restart review of this workload, or — deliberately — of every workload this registration deploys. Nothing restarts here; the review names the rollout first.'
          : 'Ask for a restart review of every workload this registration deploys. Nothing restarts here — the review names the rollout first.'}
      </p>
      <p style={{ margin: 0, display: 'flex', gap: 8, flexWrap: 'wrap' }}>
        {chosen !== null && (
          <Button
            onClick={() =>
              wiring.onReview({ registration, scope: { scope: 'one', workload: chosen } })
            }
          >
            Restart this workload…
          </Button>
        )}
        {/* One bundle ask, except where it would duplicate the single workload's own ask:
            a one-workload bundle picked by name has exactly one action. */}
        {!(single && chosen !== null) && <Button onClick={askEvery}>Restart all workloads…</Button>}
      </p>
    </section>
  );
}
