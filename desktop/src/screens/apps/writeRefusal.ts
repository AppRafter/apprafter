// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The one builder for a definitive write refusal's safe words (WI-1168), shared by all
// four Application write receipts (Remove, Restart, Rollback, Unpin). A refusal on the
// wire is the classified kind alone — no server text, no cluster object — so the only
// honest context a line can add is the operation's OWN scope: which request, on which
// object, in which namespace, on which target, and which right that request needs.
// Every one of those facts is typed (the fact arm, the receipt's fields, the transports'
// fixed addressing) — nothing here invents an authorizer, a server reason or an exit
// code, and nothing quotes the server.
//
// The outcome is scoped to the one request that was denied: "this delete did not go
// through", never "nothing changed" — other members' accepted writes, an acknowledged
// finalizer patch or a requested roll stand in their own receipt rows and stay intact.
// The next action is a NEW review, never a re-send: the run stopped, and no retry
// happens anywhere on this path.
//
// Pure words: no IPC, no React, no state.

import type { KubeErrorKind } from '../../ipc/generated/KubeErrorKind';

/** The classified kube kind alone, as a word — no server text is ever carried. */
export function kubeKindWords(kind: KubeErrorKind): string {
  switch (kind) {
    case 'unreachable':
      return 'unreachable';
    case 'unauthorized':
      return 'unauthorized';
    case 'forbidden':
      return 'forbidden';
    case 'kind_not_served':
      return 'kind not served';
    case 'object_not_found':
      return 'object not found';
    case 'other':
      return 'unclassified';
    default: {
      const rest: never = kind;
      return rest;
    }
  }
}

/**
 * The bounded scope one definitive refusal names (WI-1168), all typed:
 * - `action`: the refused request in its own words ("delete", "finalizer patch", …);
 * - `object`: the object it addresses, as the receipt holds it ("Argo CD Application
 *   'web-prod'");
 * - `namespace`: the namespace the request addresses — `null` only where a receipt that
 *   predates the wire's scope (or a demo answer) omits it;
 * - `target`: the target the run acted on, as the receipt carries it — `null` when the
 *   receipt does not carry it. A missing fact is worded as absent, never filled in from
 *   what happens to be selected elsewhere on the page.
 * - `needed`: the RBAC verb and resource the request itself addresses — a fact of the
 *   request, never of the server's authorizer.
 */
export interface WriteRefusalScope {
  readonly action: string;
  readonly object: string;
  readonly namespace: string | null;
  readonly target: string | null;
  readonly needed: string;
}

/** Where the request was aimed, as the receipt proves it — omitting what it omits. A
 *  fact that is absent (null, undefined, or blank — an answer predating the scope fields
 *  decodes without them) is worded as absent, never rendered as a value. */
const present = (fact: string | null | undefined): fact is string =>
  typeof fact === 'string' && fact !== '';

const scopeWhere = (scope: WriteRefusalScope): string => {
  const parts: string[] = [];
  if (present(scope.namespace)) parts.push(`in namespace '${scope.namespace}'`);
  if (present(scope.target)) parts.push(`on target '${scope.target}'`);
  return parts.length === 0 ? '' : ` ${parts.join(' ')}`;
};

/** The observed cause, kept distinct (WI-1168): a permission answer is not an
 * authentication answer, and neither is a conflict or a not-served kind — each with its
 * own next action. No kind is worded as another. The right the request needs is part of
 * the scope phrase, so it is said for every cause, not only the permission one. */
const refusalCause = (kind: KubeErrorKind): string => {
  switch (kind) {
    case 'forbidden':
      return 'the account lacks that right — grant it or use an account that has it';
    case 'unauthorized':
      return 'the credential was not accepted — sign in again';
    case 'object_not_found':
      return 'nothing answers where it addresses — check the object on this cluster';
    case 'kind_not_served':
      return 'this cluster does not serve the kind it addresses — check the cluster has it';
    default:
      return 'the server refused it';
  }
};

/**
 * One definitive refusal, in words (WI-1168): the request's own scope — the operation,
 * the object, the namespace and target as the receipt proves them, and the right the
 * request itself needs — then the observed cause kept distinct, then the next action.
 * The outcome stays scoped to THIS request — "this <action> did not go through" — so an
 * accepted write beside it (another member's delete, an acknowledged finalizer patch, a
 * requested roll) is never folded into the refusal, and no line claims the cluster is
 * unchanged as a whole. Nothing is re-sent: the next step is a new review, which reads
 * the world again, never a retry of the denied request.
 */
export function writeRefusalLine(kind: KubeErrorKind, scope: WriteRefusalScope): string {
  return `refused (${kubeKindWords(kind)}) — the server denied the ${scope.action} on ${scope.object}${scopeWhere(
    scope,
  )} (this request needs ${scope.needed}): ${refusalCause(kind)}. This ${scope.action} did not go through; nothing is re-sent here — ask for a new review.`;
}
