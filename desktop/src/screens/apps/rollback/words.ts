// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Rollback mount's typed verdicts, in words (WI-1117): every answer the wire can carry —
// the prepare's typed ends (generated/AppRollbackPrepared, WI-1112) and the confirmed
// execute's `RollbackExecuted` (generated/RollbackExecuted, WI-1114) — gets its own honest
// sentence, and nothing is ever dressed up as a completed sync that is not one. The Git
// arm's REQUESTED patch is the apiserver's acceptance of the targetRevision change: Argo CD
// re-renders in its own reconcile cycle afterwards, and no line here claims it synced. The
// pin arm's PLACED apply is the two pin annotations' acceptance: the workload's image move
// is the operator's reconcile work afterwards, and the pin keeps acting until Unpin. A
// conflicted, refused or unknown fact stays exactly that; a refusal names its typed why and
// claims no write.
//
// Pure words: no IPC, no React, no state. The flow (AppRollbackFlow.tsx) decides where a
// sentence shows; this module decides what it says.

import type { AppRollbackPrepared } from '../../../ipc/generated/AppRollbackPrepared';
import type { NoRollbackExecution } from '../../../ipc/generated/NoRollbackExecution';
import type { NoRollbackPlan } from '../../../ipc/generated/NoRollbackPlan';
import type { PinApplyFact } from '../../../ipc/generated/PinApplyFact';
import type { RevisionPatchFact } from '../../../ipc/generated/RevisionPatchFact';
import type { RollbackObject } from '../../../ipc/generated/RollbackObject';
import type { WidenedBy } from '../../../ipc/generated/WidenedBy';
import { writeRefusalLine } from '../writeRefusal';

/** Which object an unholdable-identity refusal speaks of, as a word. */
const rollbackObjectWords = (object: RollbackObject): string =>
  ({ registration: 'registration', application: 'Application CR' })[object];

/** Why no rollback plan was prepared (WI-1112) — every arm a typed, truthful end. */
export function noRollbackPlanLine(why: NoRollbackPlan): string {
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
      return `Two or more tracked entries share the workload name “${why.name}”, so the rollback could not be held to one object; nothing was reviewed and nothing was written.`;
    case 'ambiguous_workload':
      return `This registration's workloads could not be told apart (${why.candidates.join(
        ', ',
      )}), so the rollback was refused rather than aimed at one of them; nothing was reviewed and nothing was written.`;
    case 'unplaceable_workload':
      return `Workload “${why.workload}” has no namespace that places it, so there is nothing safe to read or roll back; nothing was reviewed and nothing was written.`;
    case 'not_synced':
      return why.workload === null
        ? `“${why.selected}” has not synced yet — no history or retained image answers for it, so there is nothing to roll back to; nothing was reviewed and nothing was written.`
        : `“${why.selected}” has not synced yet, so it deploys no workload “${why.workload}” to roll back. Wait for the first sync, then ask again; nothing was reviewed and nothing was written.`;
    case 'unholdable_identity':
      return `The rollback could not be held to the exact ${rollbackObjectWords(
        why.object,
      )} — the read could not vouch for that object; nothing was reviewed and nothing was written.`;
    case 'widened_workload':
      return widenedWorkloadLine(
        why.cause,
        why.asked,
        why.revision,
        why.application,
        why.workloads,
      );
    case 'no_op_revision':
      return `Target revision “${why.target}” matches the registration's current spec.source.targetRevision — a rollback to it would change nothing; nothing was written.`;
    case 'unresolvable_pin_ownership':
      return `The pin could not be held to workload “${why.workload}”: its CR did not resolve an owner for the pin annotations; nothing was reviewed and nothing was written.`;
    case 'git_owned_pin':
      return `Workload “${why.workload}” declares its image pin in its own manifest, so Git owns it and the next sync would revert this pin. Change the manifest instead; nothing was written.`;
    case 'foreign_pin_owner':
      return `Workload “${why.workload}”'s existing pin is held by another manager (“${why.manager}”), so this pin would fight it; nothing was reviewed and nothing was written.`;
    case 'no_op_pin':
      return `Workload “${why.workload}” is already running ${why.current} — a rollback to it would change nothing; nothing was written.`;
    case 'unusable_revision':
      return why.to === null
        ? `The registration's own history records an empty previous revision, so “previous” has nothing to fall back to; nothing was reviewed and nothing was written.`
        : `“${why.to}” is not a usable revision or digest; nothing was reviewed and nothing was written.`;
    default: {
      const rest: never = why;
      return rest;
    }
  }
}

/** The workload ask a Git resolution would have silently widened — named, never sent. */
function widenedWorkloadLine(
  cause: WidenedBy,
  asked: string,
  revision: string,
  application: string,
  workloads: number,
): string {
  const how =
    cause.fell_to === 'explicit_revision'
      ? `“${cause.to}” is a Git revision`
      : `no retained image answers for workload “${asked}”, so “previous” fell through to the Git revision ${revision}`;
  const bundle =
    workloads > 1 ? `all ${workloads} workloads of ${application}` : `the whole registration`;
  return `${how}: patching ${application}'s targetRevision moves ${bundle}, so the ask cannot be held to workload “${asked}” alone. Nothing was reviewed and nothing was written.`;
}

/** Why a confirmed execute refused before any write (WI-1114). */
export function noRollbackExecutionLine(why: NoRollbackExecution): string {
  switch (why.refused) {
    case 'wrong_target':
      return `The held plan was prepared on ${why.carried}, but this run acts on ${why.expected}. Nothing was executed.`;
    case 'review_refused':
      return noRollbackPlanLine(why.why);
    case 'no_longer_as_reviewed':
      return `The registration no longer reads as it was reviewed — “${why.about}” changed. Nothing was executed, and nothing is re-written blind: ask for a new review.`;
    case 'pin_manager_owns_other_fields':
      return `Workload “${why.workload}”'s CR carries other fields under the pin manager, so the pin apply would touch more than the two pin annotations; nothing was written.`;
    default: {
      const rest: never = why;
      return rest;
    }
  }
}

/** A prepared answer that is not a plan: the typed end, in one sentence. */
export function preparedRollbackRefusalLine(prepared: AppRollbackPrepared): string {
  switch (prepared.prepare) {
    case 'refused':
      return noRollbackPlanLine(prepared.why);
    case 'ready':
      // Unreachable from the flow (a ready plan is held and confirmed, never worded as a
      // refusal); kept total so the words module never lies about an arm it was handed.
      return 'A rollback review arrived where no confirmation was expected; nothing was written.';
    default: {
      const rest: never = prepared;
      return rest;
    }
  }
}

/** The run's own scope the Git patch's words may name (WI-1168), all typed: the
 *  registration the patch addresses, the namespace it addresses it in, and the target the
 *  receipt carries — `null` where a receipt predating the scope fields (or a demo answer)
 *  omits them, safely decoded as absent, never filled from the page's own selection. */
export interface GitPatchAbout {
  readonly application: string;
  readonly namespace: string | null;
  readonly target: string | null;
}

/** The same scope for the pin apply's words, about the workload's CR. */
export interface PinApplyAbout {
  readonly workload: string;
  readonly namespace: string | null;
  readonly target: string | null;
}

/** The ONE targetRevision patch, in words: a REQUESTED patch is never a finished sync. A
 *  definitive refusal names the patch's own request and scope (WI-1168). */
export function revisionPatchWords(fact: RevisionPatchFact, about: GitPatchAbout): string {
  switch (fact.patch) {
    case 'requested':
      return 'patch requested — the server accepted the targetRevision change; Argo CD re-renders in its own reconcile cycle afterwards, and this is not a completed sync';
    case 'conflict':
      return 'conflict — the registration no longer carries the reviewed revision; the patch was not applied';
    case 'refused':
      return writeRefusalLine(fact.kind, {
        action: 'revision patch',
        object: `Argo CD Application '${about.application}'`,
        namespace: about.namespace,
        target: about.target,
        needed: 'patch on applications.argoproj.io in that namespace',
      });
    case 'unknown':
      return 'no verdict — whether the patch landed is not known; Check status reads the registration';
    case 'not_attempted':
      return 'not attempted';
    default: {
      const rest: never = fact;
      return rest;
    }
  }
}

/** The ONE pin server-side apply, in words: a PLACED pin is never a finished rollout. A
 *  definitive refusal names the apply's own request and scope (WI-1168). */
export function pinApplyWords(fact: PinApplyFact, about: PinApplyAbout): string {
  switch (fact.pin) {
    case 'pinned':
      return 'pin placed — the server accepted the pin annotations; the workload’s image move is the operator’s reconcile work afterwards, and this is not a completed rollout';
    case 'conflict':
      return 'conflict — the workload’s CR no longer carries the reviewed identity; the pin was not applied';
    case 'refused':
      return writeRefusalLine(fact.kind, {
        action: 'pin apply',
        object: `Application CR '${about.workload}'`,
        namespace: about.namespace,
        target: about.target,
        needed: 'patch on applications.apprafter.io in that namespace',
      });
    case 'unknown':
      return 'no verdict — whether the pin landed is not known; Check status reads the workload';
    case 'not_attempted':
      return 'not attempted';
    default: {
      const rest: never = fact;
      return rest;
    }
  }
}
