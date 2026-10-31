// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// WI-674: a pure structural decoder for a finished `node status` operation outcome. The input
// is already-deserialized operation data (a future `OpEvent.finished.outcome`, an
// `Outcome<JsonValue>` assignable to `unknown`); it is never parsed or serialized. Success
// returns the EXACT input object — nested references, arrays and unknown forward-compatible
// JSON fields included; never a clone, a rebuilt Outcome, a default or a normalized value.
// Anything else throws one fixed, source-neutral `InvalidNodeOutcomeError` with no payload
// echo. This is shape validation only: no transport, no Core semantic revalidation, no
// health/swap/SSH classification, no timestamps and no reconstruction. The two exports are
// the whole public API; every helper is private.
import type { ApiUnread } from './generated/ApiUnread';
import type { ClusterReach } from './generated/ClusterReach';
import type { Field } from './generated/Field';
import type { NoClusterWhy } from './generated/NoClusterWhy';
import type { NodeStatus } from './generated/NodeStatus';
import type { NodeStatusReport } from './generated/NodeStatusReport';
import type { NodeSwapState } from './generated/NodeSwapState';
import type { Outcome } from './generated/Outcome';
import type { SshUnread } from './generated/SshUnread';
import type { SwapProvisionState } from './generated/SwapProvisionState';
import type { UiError } from './generated/UiError';

/** The only error the decoder raises, with a message that never echoes the inspected value. */
export class InvalidNodeOutcomeError extends Error {
  constructor() {
    super('The node inspection returned an invalid result.');
    this.name = 'InvalidNodeOutcomeError';
  }
}

type JsonFrame = {
  readonly value: unknown;
  readonly ancestors: ReadonlySet<unknown>;
};

const OUTCOME_TAGS: Record<Outcome<NodeStatus>['status'], true> = {
  completed: true,
  cancelled: true,
};
const NODE_STATUS_TAGS: Record<NodeStatus['status'], true> = { no_address: true, read: true };
const FIELD_TAGS: Record<Field['status'], true> = { known: true, unknown: true };
const SWAP_STATE_TAGS: Record<SwapProvisionState['status'], true> = {
  active: true,
  skipped_by_env: true,
  ineligible: true,
  eligible_not_applied: true,
  provision_failed: true,
  orphan_swapfile: true,
  unknown: true,
};
const API_UNREAD_TAGS: Record<ApiUnread['kind'], true> = {
  not_reached: true,
  forbidden: true,
  no_node: true,
};
const SSH_UNREAD_TAGS: Record<SshUnread['kind'], true> = {
  tool_missing: true,
  key_missing: true,
  key_needs_passphrase: true,
  key_refused: true,
  host_unknown: true,
  host_key_changed: true,
  unreachable: true,
  no_answer: true,
  failed: true,
};
const CLUSTER_REACH_TAGS: Record<ClusterReach['status'], true> = {
  reached: true,
  no_cluster: true,
  store_refused: true,
  tool_missing: true,
  unreachable: true,
  unauthorized: true,
  not_bootstrapped: true,
  failed: true,
};
const NO_CLUSTER_WHY_TAGS: Record<NoClusterWhy, true> = {
  not_provisioned: true,
  not_cached: true,
};

/**
 * Decode a finished `node status` outcome. Returns the input unchanged, or throws the one
 * fixed `InvalidNodeOutcomeError`: validation always ends that way, including when
 * reflective inspection of an exotic host object (a Proxy trap, say) throws something else.
 * A shape check, not a safety boundary or a semantic revalidation of what Core reported.
 */
export function decodeNodeOutcome(value: unknown): Outcome<NodeStatus> {
  try {
    assertJsonCompatible(value);
    if (!isOutcome(value)) throw new InvalidNodeOutcomeError();
    return value;
  } catch {
    throw new InvalidNodeOutcomeError();
  }
}

/**
 * The whole input must already be plain JSON: no undefined, no holes, no cycles, no getters,
 * no symbols, no bigint, no class instances and only finite numbers. Iterative with ancestor
 * tracking, so depth is unbounded and shared acyclic references stay allowed.
 */
function assertJsonCompatible(root: unknown): void {
  const stack: Array<JsonFrame> = [{ value: root, ancestors: new Set<unknown>() }];
  while (stack.length > 0) {
    const frame = stack.pop();
    if (frame === undefined) return;
    const { value, ancestors } = frame;
    if (value === null) continue;
    switch (typeof value) {
      case 'string':
      case 'boolean':
        continue;
      case 'number':
        if (!Number.isFinite(value)) throw new InvalidNodeOutcomeError();
        continue;
      case 'object':
        break;
      default:
        // undefined, function, symbol and bigint have no JSON form.
        throw new InvalidNodeOutcomeError();
    }
    if (ancestors.has(value)) throw new InvalidNodeOutcomeError();
    if (Object.getOwnPropertySymbols(value).length > 0) throw new InvalidNodeOutcomeError();
    const isArray = Array.isArray(value);
    const prototype = Object.getPrototypeOf(value);
    if (isArray) {
      if (prototype !== Array.prototype) throw new InvalidNodeOutcomeError();
    } else if (prototype !== Object.prototype && prototype !== null) {
      // Class instances, Date, Map, Set and boxed values are not plain JSON records.
      throw new InvalidNodeOutcomeError();
    }
    const childAncestors = new Set(ancestors);
    childAncestors.add(value);
    const descriptors = Object.getOwnPropertyDescriptors(value);
    if (isArray) {
      assertDenseArrayElements(descriptors, value.length, childAncestors, stack);
    } else {
      for (const descriptor of Object.values(descriptors)) {
        if ('get' in descriptor || 'set' in descriptor) throw new InvalidNodeOutcomeError();
        const propertyValue: unknown = descriptor.value;
        stack.push({ value: propertyValue, ancestors: childAncestors });
      }
    }
  }
}

/** Arrays must be dense, with only canonical index keys; `length` carries the count. */
function assertDenseArrayElements(
  descriptors: Record<string, PropertyDescriptor>,
  length: number,
  ancestors: ReadonlySet<unknown>,
  stack: Array<JsonFrame>,
): void {
  let indexCount = 0;
  for (const [key, descriptor] of Object.entries(descriptors)) {
    if (key === 'length') continue;
    const index = Number(key);
    const isIndex =
      Number.isInteger(index) && index >= 0 && index < length && String(index) === key;
    if (!isIndex) throw new InvalidNodeOutcomeError();
    if ('get' in descriptor || 'set' in descriptor) throw new InvalidNodeOutcomeError();
    const element: unknown = descriptor.value;
    stack.push({ value: element, ancestors });
    indexCount += 1;
  }
  if (indexCount !== length) throw new InvalidNodeOutcomeError();
}

function isPlainRecord(value: unknown): value is Record<string, unknown> {
  if (typeof value !== 'object' || value === null || Array.isArray(value)) return false;
  const prototype = Object.getPrototypeOf(value);
  return prototype === Object.prototype || prototype === null;
}

function isString(value: unknown): value is string {
  return typeof value === 'string';
}

function isFiniteJsonNumber(value: unknown): value is number {
  return typeof value === 'number' && Number.isFinite(value);
}

function isStringArray(value: unknown): value is Array<string> {
  if (!Array.isArray(value)) return false;
  if (Object.getPrototypeOf(value) !== Array.prototype) return false;
  if (Object.getOwnPropertySymbols(value).length > 0) return false;
  const descriptors = Object.getOwnPropertyDescriptors(value);
  let indexCount = 0;
  for (const [key, descriptor] of Object.entries(descriptors)) {
    if (key === 'length') continue;
    const index = Number(key);
    const isIndex =
      Number.isInteger(index) && index >= 0 && index < value.length && String(index) === key;
    if (!isIndex) return false;
    if ('get' in descriptor || 'set' in descriptor) return false;
    const element: unknown = descriptor.value;
    if (typeof element !== 'string') return false;
    indexCount += 1;
  }
  return indexCount === value.length;
}

function ownValue(record: Record<string, unknown>, key: string): unknown {
  // The precheck rejected own undefined values, so undefined can only mean an absent key.
  return Object.hasOwn(record, key) ? record[key] : undefined;
}

function isTableTag<T extends string>(table: Record<T, true>, value: unknown): value is T {
  return typeof value === 'string' && Object.hasOwn(table, value);
}

function isOutcome(value: unknown): value is Outcome<NodeStatus> {
  if (!isPlainRecord(value)) return false;
  const tag = ownValue(value, 'status');
  if (!isTableTag(OUTCOME_TAGS, tag)) return false;
  switch (tag) {
    case 'completed':
      return isNodeStatus(ownValue(value, 'result'));
    case 'cancelled': {
      if (!isStringArray(ownValue(value, 'cleaned'))) return false;
      return isStringArray(ownValue(value, 'left'));
    }
  }
}

function isNodeStatus(value: unknown): value is NodeStatus {
  if (!isPlainRecord(value)) return false;
  const tag = ownValue(value, 'status');
  if (!isTableTag(NODE_STATUS_TAGS, tag)) return false;
  switch (tag) {
    case 'no_address':
      return isFiniteJsonNumber(ownValue(value, 'serverId'));
    case 'read':
      return isNodeStatusReport(ownValue(value, 'report'));
  }
}

function isNodeStatusReport(value: unknown): value is NodeStatusReport {
  if (!isPlainRecord(value)) return false;
  if (!isNodeSwapState(ownValue(value, 'swap'))) return false;
  const apiUnread = ownValue(value, 'apiUnread');
  if (apiUnread !== null && !isApiUnread(apiUnread)) return false;
  const configUnread = ownValue(value, 'configUnread');
  if (configUnread !== null && !isString(configUnread)) return false;
  const sshUnread = ownValue(value, 'sshUnread');
  return sshUnread === null || isSshUnread(sshUnread);
}

function isNodeSwapState(value: unknown): value is NodeSwapState {
  if (!isPlainRecord(value)) return false;
  const nodeName = ownValue(value, 'nodeName');
  if (nodeName !== null && !isString(nodeName)) return false;
  if (typeof ownValue(value, 'sshAvailable') !== 'boolean') return false;
  if (!isSwapProvisionState(ownValue(value, 'state'))) return false;
  if (!isField(ownValue(value, 'kubeletVersion'))) return false;
  if (!isField(ownValue(value, 'failSwapOn'))) return false;
  if (!isField(ownValue(value, 'swapBehavior'))) return false;
  if (!isField(ownValue(value, 'swapCapacity'))) return false;
  if (!isField(ownValue(value, 'swapon'))) return false;
  if (!isField(ownValue(value, 'swappiness'))) return false;
  if (!isField(ownValue(value, 'gomemlimit'))) return false;
  return isField(ownValue(value, 'provisionBreadcrumb'));
}

function isSwapProvisionState(value: unknown): value is SwapProvisionState {
  if (!isPlainRecord(value)) return false;
  const tag = ownValue(value, 'status');
  if (!isTableTag(SWAP_STATE_TAGS, tag)) return false;
  switch (tag) {
    case 'active': {
      const size = ownValue(value, 'size');
      return size === null || isString(size);
    }
    case 'skipped_by_env':
      return true;
    case 'ineligible':
      return isString(ownValue(value, 'detail'));
    case 'eligible_not_applied':
      return true;
    case 'provision_failed':
      return isString(ownValue(value, 'detail'));
    case 'orphan_swapfile':
      return true;
    case 'unknown':
      return true;
  }
}

function isField(value: unknown): value is Field {
  if (!isPlainRecord(value)) return false;
  const tag = ownValue(value, 'status');
  if (!isTableTag(FIELD_TAGS, tag)) return false;
  switch (tag) {
    case 'known':
      return isString(ownValue(value, 'value'));
    case 'unknown':
      return true;
  }
}

function isApiUnread(value: unknown): value is ApiUnread {
  if (!isPlainRecord(value)) return false;
  const tag = ownValue(value, 'kind');
  if (!isTableTag(API_UNREAD_TAGS, tag)) return false;
  switch (tag) {
    case 'not_reached':
      return isClusterReach(ownValue(value, 'reach'));
    case 'forbidden':
      return isUiError(ownValue(value, 'error'));
    case 'no_node':
      return true;
  }
}

function isClusterReach(value: unknown): value is ClusterReach {
  if (!isPlainRecord(value)) return false;
  const tag = ownValue(value, 'status');
  if (!isTableTag(CLUSTER_REACH_TAGS, tag)) return false;
  switch (tag) {
    case 'no_cluster':
      return isTableTag(NO_CLUSTER_WHY_TAGS, ownValue(value, 'why'));
    case 'store_refused':
    case 'tool_missing':
    case 'unreachable':
    case 'unauthorized':
    case 'failed':
      return isUiError(ownValue(value, 'error'));
    case 'reached':
    case 'not_bootstrapped':
      return true;
  }
}

function isSshUnread(value: unknown): value is SshUnread {
  if (!isPlainRecord(value)) return false;
  const tag = ownValue(value, 'kind');
  if (!isTableTag(SSH_UNREAD_TAGS, tag)) return false;
  switch (tag) {
    case 'tool_missing':
      return isUiError(ownValue(value, 'error'));
    case 'key_missing':
    case 'key_needs_passphrase':
      return isString(ownValue(value, 'path'));
    case 'key_refused':
    case 'host_unknown':
    case 'host_key_changed':
      return true;
    case 'unreachable':
      return isString(ownValue(value, 'line'));
    case 'no_answer':
      return isFiniteJsonNumber(ownValue(value, 'secs'));
    case 'failed': {
      const exit = ownValue(value, 'exit');
      if (exit !== null && !isFiniteJsonNumber(exit)) return false;
      const line = ownValue(value, 'line');
      return line === null || isString(line);
    }
  }
}

function isUiError(value: unknown): value is UiError {
  if (!isPlainRecord(value)) return false;
  const code = ownValue(value, 'code');
  if (code !== null && !isString(code)) return false;
  if (!isString(ownValue(value, 'message'))) return false;
  const help = ownValue(value, 'help');
  if (help !== null && !isString(help)) return false;
  if (!isStringArray(ownValue(value, 'causes'))) return false;
  // The JSON precheck already validated every nested `fields` value's JSON-ness.
  return isPlainRecord(ownValue(value, 'fields'));
}
