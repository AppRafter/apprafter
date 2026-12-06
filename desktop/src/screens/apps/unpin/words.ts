// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Unpin mount's typed verdicts, in words (WI-1125): every answer the wire can carry —
// the prepare's typed ends (generated/AppUnpinPrepared, WI-1119) and the confirmed
// execute's `UnpinExecuted` (WI-1121) — gets its own honest sentence, and nothing is ever
// dressed up as a pin that is gone or images that rolled. The release's REQUESTED fact is
// the apiserver's acceptance of the pin-manager ownership change: what the workload runs
// next is its reconcile's own answer afterwards, and no line here claims the annotation
// disappeared or the image moved. Already-unpinned is the measured no-op — no plan, no
// handle, nothing written. A conflicted, refused or unknown fact stays exactly that; a
// refusal names its typed why and claims no write.
//
// Pure words: no IPC, no React, no state. The flow (AppUnpinFlow.tsx) decides where a
// sentence shows; this module decides what it says.

import type { AppUnpinPrepared } from '../../../ipc/generated/AppUnpinPrepared';
import type { NoUnpinExecution } from '../../../ipc/generated/NoUnpinExecution';
import type { NoUnpinPlan } from '../../../ipc/generated/NoUnpinPlan';
import type { RollbackObject } from '../../../ipc/generated/RollbackObject';
import type { UnpinReleaseFact } from '../../../ipc/generated/UnpinReleaseFact';
import { writeRefusalLine } from '../writeRefusal';

/** Which object an unholdable-identity refusal speaks of, as a word. */
const rollbackObjectWords = (object: RollbackObject): string =>
  ({ registration: 'registration', application: 'Application CR' })[object];

/** Why no unpin plan was prepared (WI-1119) — every arm a typed, truthful end. */
export function noUnpinPlanLine(why: NoUnpinPlan): string {
  switch (why.why) {
    case 'invalid_name':
      return `“${why.name}” is not a usable registration name, so nothing was reviewed and nothing was written.`;
    case 'missing':
      return `No visible registration answers for “${why.selected}” on this target; nothing was reviewed and nothing was written.`;
    case 'unknown_workload':
      return `No workload named “${why.asked}” is among this registration's workloads (it deploys: ${why.available.join(
        ', ',
      )}). Nothing was reviewed and nothing was written.`;
    case 'duplicate_workload':
      return `Two or more tracked entries share the workload name “${why.name}”, so the release could not be held to one object; nothing was reviewed and nothing was written.`;
    case 'ambiguous_workload':
      return `This registration's workloads could not be told apart (${why.candidates.join(
        ', ',
      )}), so the release was refused rather than aimed at one of them; nothing was reviewed and nothing was written.`;
    case 'unplaceable_workload':
      return `Workload “${why.workload}” has no namespace that places it, so there is nothing safe to read or release; nothing was reviewed and nothing was written.`;
    case 'not_synced':
      return why.workload === null
        ? `“${why.selected}” has not synced yet, so it reports no workload to release a pin from; nothing was reviewed and nothing was written.`
        : `“${why.selected}” has not synced yet, so it deploys no workload “${why.workload}” to release. Wait for the first sync, then ask again; nothing was reviewed and nothing was written.`;
    case 'unholdable_identity':
      return `The release could not be held to the exact ${rollbackObjectWords(
        why.object,
      )} — the read could not vouch for that object; nothing was reviewed and nothing was written.`;
    case 'unreadable_pin':
      return `Workload “${why.workload}”'s image-pin annotation cannot be read as an image reference, so the release could not be reviewed; nothing was reviewed and nothing was written.`;
    case 'unresolvable_pin_ownership':
      return `The pin of workload “${why.workload}” could not be proven owned: its CR did not resolve a manager for the pin annotations; nothing was reviewed and nothing was written.`;
    case 'git_owned_pin':
      return `Workload “${why.workload}” declares its image in its own manifest, so Git owns the pin and the next sync would re-pin it. Change the manifest instead; nothing was written.`;
    case 'foreign_pin_owner':
      return `Workload “${why.workload}”'s pin is held by another manager (“${why.manager}”), so releasing it would fight that manager; nothing was reviewed and nothing was written.`;
    case 'co_owned_pin':
      return `The pin annotations of workload “${why.workload}” are co-owned (${why.managers.join(
        ', ',
      )}), so no single manager was proven to hold the release; nothing was reviewed and nothing was written.`;
    case 'unowned_pin':
      return `No manager provably holds the pin of workload “${why.workload}”, so the release could not be guarded to it; nothing was reviewed and nothing was written.`;
    case 'unproven_apply_ownership':
      return `The pin of workload “${why.workload}” is held by an Apply entry this review could not prove, so the release was refused; nothing was reviewed and nothing was written.`;
    case 'unrelinquishable_pin':
      return `The pin manager of workload “${why.workload}” also claims other pin fields as Apply, so the release would relinquish more than the pin; nothing was reviewed and nothing was written.`;
    case 'unusable_pin':
      return `The image-pin annotation of workload “${why.workload}” is blank, so there is no pin reference to release; nothing was reviewed and nothing was written.`;
    case 'extra_pin_manager_fields':
      return `The pin manager of workload “${why.workload}” holds more fields than the pin itself, so the release could touch more than the pin; nothing was reviewed and nothing was written.`;
    default: {
      const rest: never = why;
      return rest;
    }
  }
}

/** Why a confirmed execute refused before any write (WI-1121). */
export function noUnpinExecutionLine(why: NoUnpinExecution): string {
  switch (why.refused) {
    case 'wrong_target':
      return `The held plan was prepared on ${why.carried}, but this run acts on ${why.expected}. Nothing was executed.`;
    case 'review_refused':
      return noUnpinPlanLine(why.why);
    case 'no_longer_as_reviewed':
      return `The workload no longer reads as it was reviewed — “${why.about}” changed. Nothing was executed, and nothing is re-written blind: ask for a new review.`;
    default: {
      const rest: never = why;
      return rest;
    }
  }
}

/** A prepared answer that is not the plan: the typed end, in one sentence. */
export function preparedUnpinRefusalLine(prepared: AppUnpinPrepared): string {
  switch (prepared.prepare) {
    case 'refused':
      return noUnpinPlanLine(prepared.why);
    case 'already_unpinned':
      // Unreachable from the flow (the measured no-op is its own shown end, never a
      // failure); kept total so the words module never lies about an arm it was handed.
      return `Workload ${prepared.workload} (namespace ${prepared.namespace}) was measured not pinned — there is no pin to release, and nothing was written.`;
    case 'ready':
      return 'An unpin review arrived where no confirmation was expected; nothing was written.';
    default: {
      const rest: never = prepared;
      return rest;
    }
  }
}

/** The ONE release server-side apply, in words: a REQUESTED release is never a moved
 *  image. A definitive refusal names the apply's own request and scope (WI-1168): the
 *  receipt's own workload, namespace and run target — `target` optional on the wire for
 *  answers that predate the field, safely decoded as absent, never claimed from the
 *  page's current selection. */
export function releaseWords(
  fact: UnpinReleaseFact,
  about: { readonly workload: string; readonly namespace: string; readonly target?: string | null },
): string {
  switch (fact.release) {
    case 'requested':
      return 'release requested — the server accepted the pin-manager ownership change; what the workload runs next is its reconcile’s own answer, and this is not a completed rollout';
    case 'conflict':
      return 'conflict — the workload’s CR no longer carries the reviewed identity; the release was not applied';
    case 'refused':
      return writeRefusalLine(fact.kind, {
        action: 'release apply',
        object: `Application CR '${about.workload}'`,
        namespace: about.namespace,
        target: about.target ?? null,
        needed: 'patch on applications.apprafter.io in that namespace',
      });
    case 'unknown':
      return 'no verdict — whether the release landed is not known; Check status reads the workload';
    case 'not_attempted':
      return 'not attempted';
    default: {
      const rest: never = fact;
      return rest;
    }
  }
}
