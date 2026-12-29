// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// Pure, factual wording helpers and change-comparison utilities for the MigrationPlan
// approval/rejection reviews and OS-confirmed execution flows (D.7, WI-1186/WI-1182).
import type { MigrationApprovalFact } from '../../ipc/generated/MigrationApprovalFact';
import type { MigrationApprovePrepared } from '../../ipc/generated/MigrationApprovePrepared';
import type { MigrationPlanDetail } from '../../ipc/generated/MigrationPlanDetail';
import type { MigrationRejectionFact } from '../../ipc/generated/MigrationRejectionFact';
import type { MigrationRejectPrepared } from '../../ipc/generated/MigrationRejectPrepared';
import type { NoMigrationApproval } from '../../ipc/generated/NoMigrationApproval';
import type { NoMigrationApprovalExecution } from '../../ipc/generated/NoMigrationApprovalExecution';
import type { NoMigrationRejection } from '../../ipc/generated/NoMigrationRejection';
import type { NoMigrationRejectionExecution } from '../../ipc/generated/NoMigrationRejectionExecution';
import { APPLICATION_REJECT_RULE, SOURCECREDENTIAL_REJECT_RULE } from './PlanDetailScreen';

/**
 * Returns true if any security- or impact-relevant content of the MigrationPlan
 * changed between the read-only detail card and the native-held review snapshot.
 */
export function detailChanged(viewed: MigrationPlanDetail, held: MigrationPlanDetail): boolean {
  const snapshot = (d: MigrationPlanDetail) =>
    JSON.stringify({
      phase: d.phase,
      scope: d.scope,
      trigger: d.trigger,
      risks: d.risks,
      changes: d.changes,
      planSteps: d.planSteps,
      previousSpecSnapshot: d.previousSpecSnapshot,
    });
  return snapshot(viewed) !== snapshot(held);
}

/** Formats a typed prepare-time refusal verbatim, keeping explicit phase absences. */
export function noMigrationApprovalLine(why: NoMigrationApproval): string {
  switch (why.why) {
    case 'missing':
      return `No MigrationPlan found at ${why.namespace}/${why.name}. Nothing was prepared and nothing was written.`;
    case 'not_pending':
      return why.observed === undefined
        ? `MigrationPlan ${why.namespace}/${why.name} records no status phase yet; an explicit pending-approval phase is required before approving. Nothing was written.`
        : `MigrationPlan ${why.namespace}/${why.name} is in phase “${why.observed}”, not pending-approval. Nothing was written.`;
    case 'unholdable_identity':
      return `MigrationPlan ${why.namespace}/${why.name} lacks a holdable cluster identity (uid/resourceVersion), so an approval guard cannot be bound. Nothing was written.`;
  }
}

export function preparedApproveRefusalLine(
  refused: Extract<MigrationApprovePrepared, { prepare: 'refused' }>,
): string {
  return noMigrationApprovalLine(refused.why);
}

/** Formats an execution-time pre-write refusal (`NoMigrationApprovalExecution`). */
export function noApprovalExecutionLine(why: NoMigrationApprovalExecution): string {
  switch (why.refused) {
    case 'wrong_target':
      return `Refused before writing: the active target changed from “${why.carried}” to “${why.expected}”. Nothing was patched.`;
    case 'review_refused':
      return noMigrationApprovalLine(why.why);
    case 'no_longer_as_reviewed':
      return `MigrationPlan ${why.namespace}/${why.name} changed between review and confirmation. Nothing was approved; prepare a fresh review before confirming.`;
  }
}

/** Formats the server patch outcome (`MigrationApprovalFact`), never claiming execution. */
export function approvalFactWords(
  fact: MigrationApprovalFact,
  ctx: { readonly target: string | null; readonly namespace: string; readonly name: string },
): string {
  const where = `${ctx.namespace}/${ctx.name}${ctx.target !== null ? ` on ${ctx.target}` : ''}`;
  switch (fact.approval) {
    case 'recorded':
      return `Approval recorded on ${where} (status.phase = approved accepted by the apiserver). Controller execution of the planned changes happens afterwards — Check status reads what the cluster reports.`;
    case 'conflict':
      return `Approval stopped cleanly on conflict (409) for ${where}: another write moved the plan first. Nothing was patched and nothing was retried.`;
    case 'refused':
      return `Approval patch was denied (${fact.kind}) for ${where}. Nothing was patched and nothing was retried.`;
    case 'unknown':
      return fact.observedPhase === undefined
        ? `The patch reply was lost for ${where}, and a follow-up readback could not confirm its phase. Nothing was retried — Check status inspects the plan again.`
        : `The patch reply was lost for ${where}. A single follow-up readback observed phase “${fact.observedPhase}” (a later reading, not a retried write).`;
    case 'not_attempted':
      return `The approval patch for ${where} was never sent (refused or cancelled before dispatch). Nothing was written.`;
  }
}

/** Formats a typed rejection prepare refusal (`NoMigrationRejection`). */
export function noMigrationRejectionLine(why: NoMigrationRejection): string {
  switch (why.why) {
    case 'missing':
      return `No MigrationPlan found at ${why.namespace}/${why.name}. Nothing was prepared and nothing was written.`;
    case 'not_pending':
      return why.observed === undefined
        ? `MigrationPlan ${why.namespace}/${why.name} records no status phase yet; an explicit pending-approval phase is required before rejecting. Nothing was written.`
        : `MigrationPlan ${why.namespace}/${why.name} is in phase “${why.observed}”, not pending-approval. Nothing was written.`;
    case 'unsupported_scope': {
      const scope = why.observedScope;
      if (scope === 'application' || scope === 'app') {
        return `Reject refused for ${why.namespace}/${why.name} (scope: ${scope}): ${APPLICATION_REJECT_RULE}. Nothing was sent.`;
      }
      if (scope === 'sourcecredential') {
        return `Reject refused for ${why.namespace}/${why.name} (scope: ${scope}): ${SOURCECREDENTIAL_REJECT_RULE}. Nothing was sent.`;
      }
      if (scope === undefined) {
        return `Reject refused for ${why.namespace}/${why.name}: the object records no scope type; only platform-scope plans may be rejected. Nothing was sent.`;
      }
      return `Reject refused for ${why.namespace}/${why.name} (scope: ${scope}): only platform-scope MigrationPlans may be rejected. Nothing was sent.`;
    }
    case 'unholdable_identity':
      return `MigrationPlan ${why.namespace}/${why.name} lacks a holdable cluster identity (uid/resourceVersion), so a rejection guard cannot be bound. Nothing was written.`;
  }
}

export function preparedRejectRefusalLine(
  refused: Extract<MigrationRejectPrepared, { prepare: 'refused' }>,
): string {
  return noMigrationRejectionLine(refused.why);
}

/** Formats an execution-time pre-write refusal (`NoMigrationRejectionExecution`). */
export function noRejectionExecutionLine(why: NoMigrationRejectionExecution): string {
  switch (why.refused) {
    case 'wrong_target':
      return `Refused before writing: the active target changed from “${why.carried}” to “${why.expected}”. Nothing was patched.`;
    case 'review_refused':
      return noMigrationRejectionLine(why.why);
    case 'no_longer_as_reviewed':
      return `MigrationPlan ${why.namespace}/${why.name} changed between review and confirmation. Nothing was rejected; prepare a fresh review before confirming.`;
  }
}

/** Formats the server patch outcome (`MigrationRejectionFact`) for platform-scope reject. */
export function rejectionFactWords(
  fact: MigrationRejectionFact,
  ctx: { readonly target: string | null; readonly namespace: string; readonly name: string },
): string {
  const where = `${ctx.namespace}/${ctx.name}${ctx.target !== null ? ` on ${ctx.target}` : ''}`;
  switch (fact.rejection) {
    case 'recorded':
      return `Rejection recorded on ${where} (status.phase = rejected accepted by the apiserver). Platform rollback execution runs separately via the controller — Check status reads what the cluster reports.`;
    case 'conflict':
      return `Rejection stopped cleanly on conflict (409) for ${where}: another write moved the plan first. Nothing was patched and nothing was retried.`;
    case 'refused':
      return `Rejection patch was denied (${fact.kind}) for ${where} (admission webhook status-writer rules or RBAC may deny external writes even on platform plans). Nothing was patched and nothing was retried.`;
    case 'unknown':
      return fact.observedPhase === undefined
        ? `The rejection patch reply was lost for ${where}, and a follow-up readback could not confirm its phase. Nothing was retried — Check status inspects the plan again.`
        : `The rejection patch reply was lost for ${where}. A single follow-up readback observed phase “${fact.observedPhase}” (a later reading, not a retried write).`;
    case 'not_attempted':
      return `The rejection patch for ${where} was never sent (refused or cancelled before dispatch). Nothing was written.`;
  }
}
