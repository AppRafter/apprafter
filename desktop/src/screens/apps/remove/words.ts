// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Remove mount's typed verdicts, in words (WI-1100): every answer the wire can carry —
// the prepare's typed ends (generated/AppRemovePrepared), and the confirmed execute's
// `RemoveApplied` (generated/RemoveApplied, WI-1097's receipts) — gets its own honest
// sentence, and nothing is ever dressed up as a disappearance that is not one. An ACCEPTED
// REQUEST (`requested`) is never worded as gone; a 409 conflict is a "re-review, never
// re-delete"; an ambiguous end stays ambiguous; and the keep-data patch's receipt is held
// beside the delete's so a confirmed patch beside a denied delete never reads as "nothing
// happened". A definitive refusal names its request's own scope (WI-1168, writeRefusal):
// which request, on which object, in which namespace, on which target, and which right it
// needs — scoped to that one request, never a cluster-wide "nothing changed".
//
// Pure words: no IPC, no React, no state. The flow (AppRemoveFlow.tsx) decides where a
// sentence shows; this module decides what it says.

import type { AppRemovePrepared } from '../../../ipc/generated/AppRemovePrepared';
import type { DeleteFact } from '../../../ipc/generated/DeleteFact';
import type { FinalizersFact } from '../../../ipc/generated/FinalizersFact';
import type { MissingIdentity } from '../../../ipc/generated/MissingIdentity';
import type { NoRemoveExecution } from '../../../ipc/generated/NoRemoveExecution';
import type { NoRemovePlan } from '../../../ipc/generated/NoRemovePlan';
import type { RemovalReceipt } from '../../../ipc/generated/RemovalReceipt';
import { writeRefusalLine } from '../writeRefusal';

export { kubeKindWords } from '../writeRefusal';

const missingIdentityWords = (missing: MissingIdentity): string =>
  ({
    name: 'its metadata.name',
    uid: 'its uid',
    resource_version: 'its resourceVersion',
    finalizers: 'its finalizers array',
  })[missing];

/** Why no remove plan was prepared (WI-1096) — every arm a typed, truthful end. */
export function noRemovePlanLine(why: NoRemovePlan): string {
  switch (why.why) {
    case 'invalid_name':
      return `“${why.name}” is not a usable registration name, so nothing was reviewed and nothing was written.`;
    case 'missing':
      return `No registration answers for “${why.selected}” on this target; nothing was reviewed and nothing was written.`;
    case 'unaddressable_group':
      return `“${why.selected}” carries no application label, so there is no logical group to review; nothing was reviewed and nothing was written.`;
    case 'group_disagrees':
      return `The group ${why.application} does not agree with the selected “${why.selected}”; nothing was reviewed and nothing was written.`;
    case 'cross_scope_group':
      return `The group ${why.application} reaches registrations outside this window’s visibility; nothing was reviewed and nothing was written.`;
    case 'duplicate_member':
      return `Two or more members of the group answer for the name “${why.name}”, so no member could be held to exactly one object; nothing was reviewed and nothing was written.`;
    case 'foreign_finalizer':
      return `“${why.registration}” carries finalizers AppRafter does not manage (${why.finalizers.join(
        ', ',
      )}), so removing it here could strand them; nothing was reviewed and nothing was written.`;
    case 'review_diverged':
      return `“${why.selected}” changed between the read and the review; nothing was reviewed and nothing was written.`;
    case 'unholdable_identity':
      return `“${why.name ?? 'the registration'}” is missing ${missingIdentityWords(
        why.missing,
      )}, so the removal cannot be held to exactly that object; nothing was reviewed and nothing was written.`;
    default: {
      const rest: never = why;
      return rest;
    }
  }
}

/** Why a confirmed execute refused before any write (WI-1097). */
export function noRemoveExecutionLine(why: NoRemoveExecution): string {
  switch (why.refused) {
    case 'wrong_target':
      return `The held plan was prepared on ${why.carried}, but this run acts on ${why.expected}. Nothing was executed.`;
    case 'review_refused':
      return noRemovePlanLine(why.why);
    case 'no_longer_as_reviewed':
      return `The registrations no longer read as they were reviewed — “${why.registration}” changed. Nothing was executed, and nothing is re-deleted blind: ask for a new review.`;
    default: {
      const rest: never = why;
      return rest;
    }
  }
}

/** A prepared answer that is not a plan: the typed end, in one sentence. */
export function preparedRemoveRefusalLine(prepared: AppRemovePrepared): string {
  switch (prepared.prepare) {
    case 'refused':
      return noRemovePlanLine(prepared.why);
    case 'ready':
      // Unreachable from the flow (a ready plan is held and confirmed, never worded as a
      // refusal); kept total so the words module never lies about an arm it was handed.
      return 'A removal review arrived where no confirmation was expected; nothing was written.';
    default: {
      const rest: never = prepared;
      return rest;
    }
  }
}

/** The run's own scope a receipt's words may name (WI-1168), all typed: the
 * registration the row is about, and the target and namespace the receipt carries.
 * `target` is null where a receipt predating the wire's scope (or a demo answer) omits
 * it — a missing fact is worded as absent, never filled from the page's own selection. */
export interface RemoveWriteAbout {
  readonly registration: string;
  readonly target: string | null;
  readonly namespace: string | null;
}

/** One finalizer change's fact, in words — kept beside the delete's, never folded into it.
 *  A definitive refusal names the patch's own request and scope (WI-1168). */
export function finalizersWords(fact: FinalizersFact, about: RemoveWriteAbout): string {
  switch (fact.change) {
    case 'acknowledged':
      return 'cleared — the server acknowledged the change';
    case 'not_done':
      return 'refused (conflict) — the whole patch was refused and nothing changed';
    case 'already_gone':
      return 'nothing to clear — the registration was already gone';
    case 'uncertain':
      return 'uncertain — the change was dispatched and no definitive verdict arrived; it may have landed, and no delete was chained onto it';
    case 'refused':
      return writeRefusalLine(fact.kind, {
        action: 'finalizer patch',
        object: `Argo CD Application '${about.registration}'`,
        namespace: about.namespace,
        target: about.target,
        needed: 'patch on applications.argoproj.io in that namespace',
      });
    case 'not_attempted':
      return 'not attempted';
    default: {
      const rest: never = fact;
      return rest;
    }
  }
}

/** One conditional delete's fact, in words: what the apiserver DID, never more. A
 *  definitive refusal names the delete's own request and scope (WI-1168) — the request's
 *  outcome stays scoped to this delete, never a cluster-wide "nothing changed". */
export function deleteWords(fact: DeleteFact, about: RemoveWriteAbout): string {
  switch (fact.outcome) {
    case 'requested':
      return 'removal requested — the server accepted the delete; this is not a confirmed disappearance';
    case 'already_gone':
      return 'already gone — the server confirms nothing answers under this name';
    case 'conflict':
      return 'conflict — the object under this name no longer carries the reviewed identity; nothing was deleted';
    case 'refused':
      return writeRefusalLine(fact.kind, {
        action: 'delete',
        object: `Argo CD Application '${about.registration}'`,
        namespace: about.namespace,
        target: about.target,
        needed: 'delete on applications.argoproj.io in that namespace',
      });
    case 'unknown':
      return 'no verdict — whether the delete landed is not known; read the list to learn';
    case 'not_attempted':
      return 'not attempted — the run stopped before this member';
    default: {
      const rest: never = fact;
      return rest;
    }
  }
}

/** One receipt as the result table's row: names and classified kinds only, never claims.
 *  `target` is the run's own target as the receipt carries it (WI-1168); the one caller
 *  is the flow, passing `receipt.target`. */
export interface ReceiptRow {
  readonly registration: string;
  readonly finalizers: string;
  readonly deletion: string;
}

export function receiptRow(receipt: RemovalReceipt, target: string | null): ReceiptRow {
  const about: RemoveWriteAbout = {
    registration: receipt.registration,
    target,
    namespace: receipt.namespace,
  };
  return {
    registration: receipt.registration,
    finalizers:
      receipt.finalizers === null
        ? 'no patch was asked'
        : finalizersWords(receipt.finalizers, about),
    deletion: deleteWords(receipt.delete, about),
  };
}
