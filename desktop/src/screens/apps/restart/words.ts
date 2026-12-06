// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Restart mount's typed verdicts, in words (WI-1111): every answer the wire can carry —
// the prepare's typed ends (generated/AppRestartPrepared, WI-1110) and the confirmed
// execute's `RestartApplied` (generated/RestartApplied, WI-1105's receipts) — gets its own
// honest sentence, and nothing is ever dressed up as a finished rollout that is not one. A
// REQUESTED roll is the apiserver's acceptance of the pod-template annotation: the pods are
// replaced by a controller afterwards, and no line here claims they were. The record's fact
// is held BESIDE the roll's, so a requested roll whose record failed stays visible as the
// partial change it is; an ambiguous end stays ambiguous; and a stopped run's untouched tail
// is named, never retried.
//
// Pure words: no IPC, no React, no state. The flow (AppRestartFlow.tsx) decides where a
// sentence shows; this module decides what it says.

import type { AppRestartPrepared } from '../../../ipc/generated/AppRestartPrepared';
import type { NoRestartExecution } from '../../../ipc/generated/NoRestartExecution';
import type { NoRestartPlan } from '../../../ipc/generated/NoRestartPlan';
import type { RecordFact } from '../../../ipc/generated/RecordFact';
import type { RestartObject } from '../../../ipc/generated/RestartObject';
import type { RestartReceipt } from '../../../ipc/generated/RestartReceipt';
import type { RestartReview } from '../../../ipc/generated/RestartReview';
import type { RollFact } from '../../../ipc/generated/RollFact';
import { writeRefusalLine } from '../writeRefusal';

/** Which object an unholdable-identity refusal speaks of, as a word. */
const restartObjectWords = (object: RestartObject): string =>
  ({ registration: 'registration', deployment: 'Deployment', application: 'Application CR' })[
    object
  ];

/** Why no restart plan was prepared (WI-1103) — every arm a typed, truthful end. */
export function noRestartPlanLine(why: NoRestartPlan): string {
  switch (why.why) {
    case 'invalid_name':
      return `“${why.name}” is not a usable registration name, so nothing was reviewed and nothing was written.`;
    case 'missing':
      return `No visible registration answers for “${why.selected}” on this target; nothing was reviewed and nothing was written.`;
    case 'no_observed_inventory':
      return `“${why.selected}” reports no observed workloads to restart, so there is nothing a restart could address; nothing was reviewed and nothing was written.`;
    case 'raw_workloads':
      return `“${why.selected}” tracks no AppRafter workloads — its rendered workloads are Argo CD's own, and the next sync would revert a restart; nothing was reviewed and nothing was written.`;
    case 'unknown_workload':
      return `No workload named “${why.asked}” is among this registration's workloads (it deploys: ${why.available.join(
        ', ',
      )}). Nothing was reviewed and nothing was written.`;
    case 'unplaceable_workload':
      return `Workload “${why.workload}” has no namespace that places it, so there is nothing safe to read or roll; nothing was reviewed and nothing was written.`;
    case 'duplicate_workload':
      return `Two or more tracked entries share the workload name “${why.name}”, so the restart could not be held to one object each; nothing was reviewed and nothing was written.`;
    case 'missing_deployment':
      return `The Deployment of workload “${why.workload}” is not in namespace ${why.namespace}, so the roll has nothing to land on; nothing was reviewed and nothing was written.`;
    case 'unholdable_identity':
      return `The restart could not be held to the exact ${restartObjectWords(why.object)}${
        why.workload === null ? '' : ` of workload “${why.workload}”`
      } — the read could not vouch for that object; nothing was reviewed and nothing was written.`;
    case 'nothing_to_replace':
      return noRestartReviewLine(why.review);
    default: {
      const rest: never = why;
      return rest;
    }
  }
}

/** The WI-1102 review's refused arm, in words: every idle cause, and the live siblings that
 *  may still be restarted one by one. */
export function noRestartReviewLine(review: RestartReview): string {
  if (review.review !== 'refused') {
    // Unreachable from the flow (a proceeding review is confirmed, never worded as a
    // refusal); kept total so the words module never lies about an arm it was handed.
    return 'A proceeding restart review arrived where a refusal was expected; nothing was written.';
  }
  const causes = review.idle
    .map((workload) =>
      workload.pre_restore_replicas !== null
        ? `“${workload.name}” is mid-restore — its pre-restore replica count (${workload.pre_restore_replicas}) is recorded and it has not scaled back yet`
        : `“${workload.name}” is scaled to zero`,
    )
    .join('; ');
  const live = review.live.map((workload) => workload.name).join(', ');
  return `Nothing would be replaced, so the restart was refused before anything was written — ${causes}. Nothing was rolled. The live workloads${
    live === '' ? '' : ` (${live})`
  } can still be restarted one by one.`;
}

/** Why a confirmed execute refused before any write (WI-1105). */
export function noRestartExecutionLine(why: NoRestartExecution): string {
  switch (why.refused) {
    case 'wrong_target':
      return `The held plan was prepared on ${why.carried}, but this run acts on ${why.expected}. Nothing was executed.`;
    case 'review_refused':
      return noRestartPlanLine(why.why);
    case 'no_longer_as_reviewed':
      return `The registration or its workloads no longer read as they were reviewed — “${why.about}” changed. Nothing was executed, and nothing is re-rolled blind: ask for a new review.`;
    default: {
      const rest: never = why;
      return rest;
    }
  }
}

/** A prepared answer that is not a plan: the typed end, in one sentence. */
export function preparedRestartRefusalLine(prepared: AppRestartPrepared): string {
  switch (prepared.prepare) {
    case 'refused':
      return noRestartPlanLine(prepared.why);
    case 'ready':
      // Unreachable from the flow (a ready plan is held and confirmed, never worded as a
      // refusal); kept total so the words module never lies about an arm it was handed.
      return 'A restart review arrived where no confirmation was expected; nothing was written.';
    default: {
      const rest: never = prepared;
      return rest;
    }
  }
}

/** The run's own scope a restart receipt's words may name (WI-1168), all typed: the
 *  workload the row is about, its namespace, and the target the receipt carries — `null`
 *  where a receipt predating the wire's scope (or a demo answer) omits it, worded as
 *  absent, never filled from the page's own selection. */
export interface RestartWriteAbout {
  readonly workload: string;
  readonly namespace: string;
  readonly target: string | null;
}

/** One held workload's roll apply, in words: a REQUESTED roll is never a finished rollout.
 *  A definitive refusal names the apply's own request and scope (WI-1168). */
export function rollWords(fact: RollFact, about: RestartWriteAbout): string {
  switch (fact.roll) {
    case 'requested':
      return 'roll requested — the server accepted the pod-template annotation; a controller replaces the pods afterwards, and this is not a finished rollout';
    case 'conflict':
      return 'conflict — the Deployment no longer carries the reviewed identity; the annotation was not applied';
    case 'refused':
      return writeRefusalLine(fact.kind, {
        action: 'roll apply',
        object: `Deployment '${about.workload}'`,
        namespace: about.namespace,
        target: about.target,
        needed: 'patch on deployments in that namespace',
      });
    case 'unknown':
      return 'no verdict — whether the roll landed is not known; Check status reads the registration';
    case 'not_attempted':
      return 'not attempted — the run stopped before this workload';
    default: {
      const rest: never = fact;
      return rest;
    }
  }
}

/**
 * The review's two remediation facts, in the CLI's own words (WI-1167, ADR 0064's prompt):
 * the roll re-applies the pod template that is ALREADY applied, so the new pods pick up
 * Secret and ConfigMap values that changed since the old pods started — and a restart is
 * not a remedy for failing probes, because a pod that crashes on this template crashes
 * again on it. The flow (AppRestartFlow.tsx) shows both in the confirm, where a reader
 * under pressure is already looking; this module only says them.
 */
export const restartTemplateFacts: readonly string[] = [
  'The pod template does not change: the new pods start from the spec that is already applied, so they pick up Secret and ConfigMap values that changed since the old pods started.',
  'It is not a remedy for failing probes — a pod that crashes on this template will crash again on it.',
];

/** One held workload's record apply, in words — held beside the roll's, so a requested roll
 *  whose record failed stays visible as the partial change it is. A definitive refusal
 *  names the apply's own request and scope (WI-1168). */
export function recordWords(fact: RecordFact, about: RestartWriteAbout): string {
  switch (fact.record) {
    case 'recorded':
      return 'recorded — the restart record was written on the workload’s CR';
    case 'absent':
      return 'absent — the workload’s CR was not there at the run, so there was no record to write; the roll above stands on its own';
    case 'conflict':
      return 'conflict — the CR no longer carries the reviewed identity; nothing was recorded';
    case 'refused':
      return writeRefusalLine(fact.kind, {
        action: 'record apply',
        object: `Application CR '${about.workload}'`,
        namespace: about.namespace,
        target: about.target,
        needed: 'patch on applications.apprafter.io in that namespace',
      });
    case 'unknown':
      return 'no verdict — whether the record landed is not known; Check status reads the registration';
    case 'not_attempted':
      return 'not attempted — the run stopped before this workload';
    default: {
      const rest: never = fact;
      return rest;
    }
  }
}

/** One receipt as the result table's row: names and classified kinds only, never claims. */
export interface RestartReceiptRow {
  readonly workload: string;
  readonly namespace: string;
  readonly roll: string;
  readonly record: string;
}

export function receiptRow(receipt: RestartReceipt, target: string | null): RestartReceiptRow {
  const about: RestartWriteAbout = {
    workload: receipt.workload,
    namespace: receipt.namespace,
    target,
  };
  return {
    workload: receipt.workload,
    namespace: receipt.namespace,
    roll: rollWords(receipt.roll, about),
    record: recordWords(receipt.record, about),
  };
}
