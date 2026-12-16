// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// WI-674: the pure structural node outcome decoder, tested against genuine facts only. The
// positive business reports are exactly the generated H1 pack's four real `node status`
// outcomes plus the existing `cancelled()` protocol helper (its own operation metadata, no
// installHarness). Every negative is an authored invalid unknown value or a corruption of a
// fresh `structuredClone` — the original pack is never mutated. The forward-compat tests add
// only opaque extra JSON metadata, a null-prototype record and a depth-128 opaque chain: no
// new business state, no UI fixture, no claim that Rust produced the extra metadata.
import { describe, expect, test } from 'bun:test';
import { cancelled } from '../test/ipc';
import { H1_SCREEN_FIXTURES } from './generated/fixtures/h1-screens';
import { decodeNodeOutcome, InvalidNodeOutcomeError } from './nodeOutcome';

const pack = H1_SCREEN_FIXTURES;

/** Taken before any decoder call, so every earlier test's hygiene is checked at the end. */
const PACK_NODE_BASELINE = JSON.stringify(pack.node);

type NodeFixtureId = keyof typeof pack.node;

const NODE_IDS: Array<NodeFixtureId> = [
  'node-active-full',
  'node-api-active-ssh-unavailable',
  'node-kube-unavailable-ssh-active',
  'node-no-address',
];

const SWAP_FIELDS: Array<string> = [
  'kubeletVersion',
  'failSwapOn',
  'swapBehavior',
  'swapCapacity',
  'swapon',
  'swappiness',
  'gomemlimit',
  'provisionBreadcrumb',
];

const INVALID_MESSAGE = 'The node inspection returned an invalid result.';

function isPlainRecordValue(value: unknown): value is Record<string, unknown> {
  if (typeof value !== 'object' || value === null || Array.isArray(value)) return false;
  const prototype = Object.getPrototypeOf(value);
  return prototype === Object.prototype || prototype === null;
}

function recordAt(
  record: Record<string, unknown> | null,
  key: string,
): Record<string, unknown> | null {
  if (record === null || !Object.hasOwn(record, key)) return null;
  const child: unknown = record[key];
  return isPlainRecordValue(child) ? child : null;
}

function recordAtPath(root: unknown, path: Array<string>): Record<string, unknown> | null {
  let record = isPlainRecordValue(root) ? root : null;
  for (const key of path) record = recordAt(record, key);
  return record;
}

function valueAtPath(root: unknown, path: readonly string[]): unknown {
  let value: unknown = root;
  for (const key of path) {
    const record = isPlainRecordValue(value) ? value : null;
    if (record === null || !Object.hasOwn(record, key)) return undefined;
    value = record[key];
  }
  return value;
}

function cloneOf(id: NodeFixtureId): unknown {
  return structuredClone(pack.node[id]);
}

function expectRejected(value: unknown): void {
  expect(() => decodeNodeOutcome(value)).toThrow(InvalidNodeOutcomeError);
}

/** The contract's one sanctioned malformed wrapper: a forbidden apiUnread with a bad error. */
function expectForbiddenRejected(errorSpecimen: unknown): void {
  const clone = cloneOf('node-active-full');
  const report = recordAtPath(clone, ['result', 'report']);
  if (report === null) throw new Error('node-active-full drift');
  Reflect.set(report, 'apiUnread', { error: errorSpecimen, kind: 'forbidden' });
  expectRejected(clone);
}

describe('decodeNodeOutcome', () => {
  test('genuine node outcomes keep outer, nested and raw identity', () => {
    const sortedNodeIds: Array<string> = [...NODE_IDS].sort();
    expect(sortedNodeIds).toEqual(Object.keys(pack.node).sort());
    const swapPath = ['result', 'report', 'swap'];
    const statePath = ['result', 'report', 'swap', 'state'];
    for (const id of NODE_IDS) {
      const outcome = pack.node[id];
      const decoded = decodeNodeOutcome(outcome);
      expect(decoded).toBe(outcome);
      expect(recordAtPath(decoded, swapPath)).toBe(recordAtPath(outcome, swapPath));
      expect(recordAtPath(decoded, statePath)).toBe(recordAtPath(outcome, statePath));
    }
    const activeFull = pack.node['node-active-full'];
    const decodedActive = decodeNodeOutcome(activeFull);
    expect(decodedActive).toBe(activeFull);
    if (decodedActive.status === 'completed' && decodedActive.result.status === 'read') {
      const swap = decodedActive.result.report.swap;
      expect(swap).toBe(activeFull.result.report.swap);
      expect(swap.nodeName).toBe('solo-1');
      expect(swap.sshAvailable).toBe(true);
      expect(swap.state).toEqual({ size: '4G', status: 'active' });
      expect(swap.failSwapOn).toEqual({ status: 'known', value: 'false' });
      if (swap.failSwapOn.status !== 'known') throw new Error('node-active-full drift');
      expect(swap.failSwapOn.value).toBe('false');
      expect(decodedActive.result.report.apiUnread).toBeNull();
      expect(decodedActive.result.report.configUnread).toBeNull();
      expect(decodedActive.result.report.sshUnread).toBeNull();
    }
    const noAddress = pack.node['node-no-address'];
    const decodedNoAddress = decodeNodeOutcome(noAddress);
    expect(decodedNoAddress).toBe(noAddress);
    if (decodedNoAddress.status === 'completed') {
      if (decodedNoAddress.result.status === 'no_address') {
        expect(decodedNoAddress.result.serverId).toBe(7);
      }
    }
  });

  test('the existing cancelled protocol outcome decodes unchanged', () => {
    const event = cancelled();
    if (event.kind !== 'finished') throw new Error('cancelled() gave a non-finished event');
    const outcome = event.outcome;
    const decoded = decodeNodeOutcome(outcome);
    expect<unknown>(decoded).toBe(outcome);
    if (outcome.status !== 'cancelled') throw new Error('cancelled() gave a different outcome');
    if (decoded.status !== 'cancelled') throw new Error('cancelled outcome decoded as completed');
    expect(decoded.cleaned).toBe(outcome.cleaned);
    expect(decoded.left).toBe(outcome.left);
    expect(decoded.cleaned).toEqual([]);
    expect(decoded.left).toEqual([]);
  });

  test('primitive, null and array outer values are rejected', () => {
    const invalidOuterValues: Array<unknown> = [
      undefined,
      null,
      false,
      true,
      0,
      -1,
      1.5,
      Number.NaN,
      Number.POSITIVE_INFINITY,
      Number.NEGATIVE_INFINITY,
      '',
      'completed',
      '{ status: 1 }',
      [],
      ['node-active-full'],
      [{ error: 'nope', kind: 'forbidden' }],
      10n,
      Symbol('outcome'),
    ];
    for (const value of invalidOuterValues) expectRejected(value);
    expect(() => decodeNodeOutcome(undefined)).toThrow(INVALID_MESSAGE);
    expect(new InvalidNodeOutcomeError().message).toBe(INVALID_MESSAGE);
    expect(new InvalidNodeOutcomeError()).toBeInstanceOf(Error);
    expect(new InvalidNodeOutcomeError()).toBeInstanceOf(InvalidNodeOutcomeError);
  });

  test('missing or unknown Outcome discriminants and payloads are rejected', () => {
    const genuine = cloneOf('node-active-full');
    const result = recordAtPath(genuine, ['result']);
    const malformedOutcomes: Array<unknown> = [
      {},
      { status: undefined },
      { status: null },
      { status: 42 },
      { status: 'completed' },
      { status: 'cancelled' },
      { status: 'aborted' },
      { status: 'aborted', result },
      { status: 'COMPLETED', result },
      { status: 'completed ', result },
    ];
    for (const value of malformedOutcomes) expectRejected(value);
    const missingTag = cloneOf('node-active-full');
    const root = recordAtPath(missingTag, []);
    if (root === null) throw new Error('node-active-full drift');
    Reflect.deleteProperty(root, 'status');
    expectRejected(missingTag);
  });

  test('invalid NodeStatus discriminators and result slots are rejected', () => {
    const specimens: Array<unknown> = [
      null,
      false,
      42,
      [],
      {},
      { status: 'read' },
      { status: 'no_address' },
      { status: 'banana' },
      { status: 'read', report: null },
      { status: 'READ', report: null },
    ];
    for (const specimen of specimens) {
      const clone = cloneOf('node-active-full');
      const root = recordAtPath(clone, []);
      if (root === null) throw new Error('node-active-full drift');
      Reflect.set(root, 'result', specimen);
      expectRejected(clone);
    }
  });

  test('no_address serverId rejects wrong types and nonfinite numbers', () => {
    const badServerIds: Array<unknown> = [
      '7',
      true,
      null,
      {},
      [],
      [7],
      Number.NaN,
      Number.POSITIVE_INFINITY,
      Number.NEGATIVE_INFINITY,
    ];
    for (const specimen of badServerIds) {
      const clone = cloneOf('node-no-address');
      const result = recordAtPath(clone, ['result']);
      if (result === null) throw new Error('node-no-address drift');
      Reflect.set(result, 'serverId', specimen);
      expectRejected(clone);
    }
    const missing = cloneOf('node-no-address');
    const missingResult = recordAtPath(missing, ['result']);
    if (missingResult === null) throw new Error('node-no-address drift');
    Reflect.deleteProperty(missingResult, 'serverId');
    expectRejected(missing);
  });

  test('missing or wrong report and swap record shapes are rejected', () => {
    const badReports: Array<unknown> = [null, false, 42, 'read', [], {}];
    for (const specimen of badReports) {
      const clone = cloneOf('node-active-full');
      const root = recordAtPath(clone, []);
      if (root === null) throw new Error('node-active-full drift');
      Reflect.set(root, 'result', { report: specimen, status: 'read' });
      expectRejected(clone);
    }
    const missingReport = cloneOf('node-active-full');
    const missingResult = recordAtPath(missingReport, ['result']);
    if (missingResult === null) throw new Error('node-active-full drift');
    Reflect.deleteProperty(missingResult, 'report');
    expectRejected(missingReport);
    const badSwaps: Array<unknown> = [null, false, 42, [], {}, { nodeName: 'solo-1' }];
    for (const specimen of badSwaps) {
      const clone = cloneOf('node-active-full');
      const report = recordAtPath(clone, ['result', 'report']);
      if (report === null) throw new Error('node-active-full drift');
      Reflect.set(report, 'swap', specimen);
      expectRejected(clone);
    }
  });

  test('required nullable report, nodeName and size fields cannot be absent', () => {
    const deletions: Array<{ key: string; path: Array<string> }> = [
      { key: 'apiUnread', path: ['result', 'report'] },
      { key: 'configUnread', path: ['result', 'report'] },
      { key: 'sshUnread', path: ['result', 'report'] },
      { key: 'nodeName', path: ['result', 'report', 'swap'] },
      { key: 'size', path: ['result', 'report', 'swap', 'state'] },
    ];
    for (const deletion of deletions) {
      const clone = cloneOf('node-active-full');
      const slot = recordAtPath(clone, deletion.path);
      if (slot === null) throw new Error('node-active-full drift');
      Reflect.deleteProperty(slot, deletion.key);
      expectRejected(clone);
    }
    const nullSizeClone = cloneOf('node-api-active-ssh-unavailable');
    const nullSizeState = recordAtPath(nullSizeClone, ['result', 'report', 'swap', 'state']);
    if (nullSizeState === null) throw new Error('ssh-unavailable fixture drift');
    Reflect.deleteProperty(nullSizeState, 'size');
    expectRejected(nullSizeClone);
  });

  test('sshAvailable rejects non-booleans without string coercion', () => {
    const specimens: Array<unknown> = ['true', 'false', 0, 1, null, undefined, {}, []];
    for (const specimen of specimens) {
      const clone = cloneOf('node-active-full');
      const swap = recordAtPath(clone, ['result', 'report', 'swap']);
      if (swap === null) throw new Error('node-active-full drift');
      Reflect.set(swap, 'sshAvailable', specimen);
      expectRejected(clone);
    }
    const missing = cloneOf('node-active-full');
    const missingSwap = recordAtPath(missing, ['result', 'report', 'swap']);
    if (missingSwap === null) throw new Error('node-active-full drift');
    Reflect.deleteProperty(missingSwap, 'sshAvailable');
    expectRejected(missing);
  });

  test('all eight Fields reject wrong tags and bad known values', () => {
    const badFields: Array<unknown> = [
      null,
      false,
      42,
      [],
      {},
      { status: 'banana' },
      { status: 'KNOWN', value: 'x' },
      { status: 'known' },
      { status: 'known', value: null },
      { status: 'known', value: 42 },
      { status: 'known', value: false },
      { status: 'known', value: [] },
      { status: 'known', value: {} },
    ];
    for (const fieldName of SWAP_FIELDS) {
      for (const specimen of badFields) {
        const clone = cloneOf('node-active-full');
        const swap = recordAtPath(clone, ['result', 'report', 'swap']);
        if (swap === null) throw new Error('node-active-full drift');
        Reflect.set(swap, fieldName, specimen);
        expectRejected(clone);
      }
      const missing = cloneOf('node-active-full');
      const missingSwap = recordAtPath(missing, ['result', 'report', 'swap']);
      if (missingSwap === null) throw new Error('node-active-full drift');
      Reflect.deleteProperty(missingSwap, fieldName);
      expectRejected(missing);
    }
  });

  test('SwapProvisionState rejects bad tags, sizes and missing details', () => {
    const badStates: Array<unknown> = [
      null,
      false,
      42,
      [],
      {},
      { status: 'ACTIVE', size: null },
      { status: 'provisioned' },
      { status: 'active' },
      { status: 'active', size: 42 },
      { status: 'active', size: false },
      { status: 'ineligible' },
      { status: 'ineligible', detail: 42 },
      { status: 'ineligible', detail: null },
      { status: 'provision_failed' },
      { status: 'provision_failed', detail: 42 },
    ];
    for (const specimen of badStates) {
      const clone = cloneOf('node-active-full');
      const swap = recordAtPath(clone, ['result', 'report', 'swap']);
      if (swap === null) throw new Error('node-active-full drift');
      Reflect.set(swap, 'state', specimen);
      expectRejected(clone);
    }
    const genuine = cloneOf('node-api-active-ssh-unavailable');
    const state = recordAtPath(genuine, ['result', 'report', 'swap', 'state']);
    if (state === null) throw new Error('ssh-unavailable fixture drift');
    Reflect.set(state, 'size', 4);
    expectRejected(genuine);
  });

  test('ApiUnread and ClusterReach reject bad tags, payloads and errors', () => {
    const genuineNullApi = pack.node['node-active-full'];
    const decodedNullApi = decodeNodeOutcome(genuineNullApi);
    expect<unknown>(decodedNullApi).toBe(genuineNullApi);
    if (decodedNullApi.status === 'completed' && decodedNullApi.result.status === 'read') {
      expect(decodedNullApi.result.report.apiUnread).toBeNull();
    }
    const badApiUnread: Array<unknown> = [
      false,
      42,
      [],
      {},
      { kind: 'banana' },
      { kind: 'NOT_REACHED' },
      { kind: 'forbidden' },
      { kind: 'forbidden', error: null },
      { kind: 'forbidden', error: {} },
      { kind: 'not_reached' },
      { kind: 'not_reached', reach: null },
      { kind: 'not_reached', reach: {} },
      { kind: 'not_reached', reach: { status: 'banana' } },
      { kind: 'not_reached', reach: { status: 'no_cluster' } },
      { kind: 'not_reached', reach: { status: 'no_cluster', why: 'maybe' } },
      { kind: 'not_reached', reach: { status: 'no_cluster', why: null } },
      { kind: 'not_reached', reach: { status: 'not_cached' } },
      { kind: 'not_reached', reach: { status: 'store_refused' } },
    ];
    for (const specimen of badApiUnread) {
      const clone = cloneOf('node-active-full');
      const report = recordAtPath(clone, ['result', 'report']);
      if (report === null) throw new Error('node-active-full drift');
      Reflect.set(report, 'apiUnread', specimen);
      expectRejected(clone);
    }
    const wrongWhy = cloneOf('node-kube-unavailable-ssh-active');
    const reach = recordAtPath(wrongWhy, ['result', 'report', 'apiUnread', 'reach']);
    if (reach === null) throw new Error('kube-unavailable fixture drift');
    Reflect.set(reach, 'why', 'provisioned');
    expectRejected(wrongWhy);
    const missingWhy = cloneOf('node-kube-unavailable-ssh-active');
    const otherReach = recordAtPath(missingWhy, ['result', 'report', 'apiUnread', 'reach']);
    if (otherReach === null) throw new Error('kube-unavailable fixture drift');
    Reflect.deleteProperty(otherReach, 'why');
    expectRejected(missingWhy);
  });

  test('SshUnread rejects bad discriminators, payloads and missing keys', () => {
    const genuineNullSsh = pack.node['node-active-full'];
    const decodedNullSsh = decodeNodeOutcome(genuineNullSsh);
    expect<unknown>(decodedNullSsh).toBe(genuineNullSsh);
    if (decodedNullSsh.status === 'completed' && decodedNullSsh.result.status === 'read') {
      expect(decodedNullSsh.result.report.sshUnread).toBeNull();
    }
    const badSshUnread: Array<unknown> = [
      false,
      42,
      [],
      {},
      { kind: 'banana' },
      { kind: 'UNREACHABLE', line: 'x' },
      { kind: 'tool_missing' },
      { kind: 'tool_missing', error: null },
      { kind: 'tool_missing', error: {} },
      { kind: 'key_missing' },
      { kind: 'key_missing', path: null },
      { kind: 'key_missing', path: 42 },
      { kind: 'key_needs_passphrase' },
      { kind: 'key_needs_passphrase', path: 42 },
      { kind: 'unreachable' },
      { kind: 'unreachable', line: null },
      { kind: 'unreachable', line: 42 },
      { kind: 'no_answer' },
      { kind: 'no_answer', secs: '5' },
      { kind: 'no_answer', secs: Number.NaN },
      { kind: 'failed' },
      { kind: 'failed', exit: null },
      { kind: 'failed', exit: '1', line: null },
      { kind: 'failed', exit: 1 },
      { kind: 'failed', exit: Number.NaN, line: null },
    ];
    for (const specimen of badSshUnread) {
      const clone = cloneOf('node-active-full');
      const report = recordAtPath(clone, ['result', 'report']);
      if (report === null) throw new Error('node-active-full drift');
      Reflect.set(report, 'sshUnread', specimen);
      expectRejected(clone);
    }
    const genuine = cloneOf('node-api-active-ssh-unavailable');
    const sshUnread = recordAtPath(genuine, ['result', 'report', 'sshUnread']);
    if (sshUnread === null) throw new Error('ssh-unavailable fixture drift');
    Reflect.deleteProperty(sshUnread, 'line');
    expectRejected(genuine);
  });

  test('UiError rejects missing required fields and bad causes or fields', () => {
    const badErrors: Array<unknown> = [
      null,
      false,
      42,
      [],
      {},
      { message: 'm' },
      { code: 42, message: 'm', help: null, causes: [], fields: {} },
      { code: null, help: null, causes: [], fields: {} },
      { code: null, message: 42, help: null, causes: [], fields: {} },
      { code: null, message: 'm', causes: [], fields: {} },
      { code: null, message: 'm', help: 42, causes: [], fields: {} },
      { code: null, message: 'm', help: null, fields: {} },
      { code: null, message: 'm', help: null, causes: 'none', fields: {} },
      { code: null, message: 'm', help: null, causes: [null], fields: {} },
      { code: null, message: 'm', help: null, causes: [42], fields: {} },
      { code: null, message: 'm', help: null, causes: {}, fields: {} },
      { code: null, message: 'm', help: null, causes: [] },
      { code: null, message: 'm', help: null, causes: [], fields: null },
      { code: null, message: 'm', help: null, causes: [], fields: [] },
      { code: null, message: 'm', help: null, causes: [], fields: 'none' },
    ];
    for (const specimen of badErrors) expectForbiddenRejected(specimen);
    const missingMessage = structuredClone(pack.fence);
    Reflect.deleteProperty(missingMessage, 'message');
    expectForbiddenRejected(missingMessage);
    const numericCauses = structuredClone(pack.fence);
    Reflect.set(numericCauses, 'causes', 42);
    expectForbiddenRejected(numericCauses);
  });

  test('cancelled rejects missing or non-string cleaned and left arrays', () => {
    const event = cancelled();
    if (event.kind !== 'finished') throw new Error('cancelled() gave a non-finished event');
    const outcome = event.outcome;
    if (outcome.status !== 'cancelled') throw new Error('cancelled() gave a different outcome');
    const badArrays: Array<unknown> = [
      null,
      false,
      42,
      'cleaned',
      {},
      [null],
      [42],
      ['a', 42],
      ['a', undefined],
    ];
    for (const specimen of badArrays) {
      Reflect.set(outcome, 'cleaned', specimen);
      expectRejected(outcome);
    }
    Reflect.set(outcome, 'cleaned', []);
    for (const specimen of badArrays) {
      Reflect.set(outcome, 'left', specimen);
      expectRejected(outcome);
    }
    Reflect.set(outcome, 'left', []);
    const sparse: Array<string> = ['a', 'b'];
    Reflect.deleteProperty(sparse, '0');
    Reflect.set(outcome, 'cleaned', sparse);
    expectRejected(outcome);
    Reflect.set(outcome, 'cleaned', []);
    Reflect.deleteProperty(outcome, 'cleaned');
    expectRejected(outcome);
    Reflect.deleteProperty(outcome, 'left');
    expectRejected(outcome);
  });

  test('nonJSON values, class instances and undefined extras are rejected', () => {
    class NotJson {
      note = 'not json';
    }
    const specimens: Array<unknown> = [
      undefined,
      new Date(0),
      new Map(),
      new Set(),
      new NotJson(),
      10n,
      Symbol('mystery'),
      Number.NaN,
      Number.POSITIVE_INFINITY,
      () => 'function',
    ];
    for (const specimen of specimens) {
      const clone = cloneOf('node-active-full');
      const swap = recordAtPath(clone, ['result', 'report', 'swap']);
      if (swap === null) throw new Error('node-active-full drift');
      Reflect.set(swap, 'extraOpaque', specimen);
      expectRejected(clone);
    }
    expectRejected(new NotJson());
    const undefinedSlot = cloneOf('node-active-full');
    const swap = recordAtPath(undefinedSlot, ['result', 'report', 'swap']);
    if (swap === null) throw new Error('node-active-full drift');
    Reflect.set(swap, 'swapon', undefined);
    expectRejected(undefinedSlot);
    const noAnswer = cloneOf('node-active-full');
    const report = recordAtPath(noAnswer, ['result', 'report']);
    if (report === null) throw new Error('node-active-full drift');
    Reflect.set(report, 'sshUnread', { kind: 'no_answer', secs: Number.NaN });
    expectRejected(noAnswer);
    const hostile = new Proxy(
      { note: 'opaque' },
      {
        ownKeys() {
          throw new Error('opaque-private-marker');
        },
      },
    );
    const proxyClone = cloneOf('node-active-full');
    const proxySwap = recordAtPath(proxyClone, ['result', 'report', 'swap']);
    if (proxySwap === null) throw new Error('node-active-full drift');
    Reflect.set(proxySwap, 'extraOpaque', hostile);
    let thrown: unknown = null;
    try {
      decodeNodeOutcome(proxyClone);
      throw new Error('the hostile proxy was accepted');
    } catch (caught) {
      thrown = caught;
    }
    expect(thrown).toBeInstanceOf(InvalidNodeOutcomeError);
    if (thrown instanceof InvalidNodeOutcomeError) {
      expect(thrown.message).toBe(INVALID_MESSAGE);
    }
  });

  test('cycles are rejected while shared acyclic metadata is preserved', () => {
    const cyclic = cloneOf('node-active-full');
    const cyclicSwap = recordAtPath(cyclic, ['result', 'report', 'swap']);
    if (cyclicSwap === null) throw new Error('node-active-full drift');
    const loop: Record<string, unknown> = { note: 'opaque' };
    Reflect.set(loop, 'self', loop);
    Reflect.set(cyclicSwap, 'extraOpaque', loop);
    expectRejected(cyclic);
    const backRef = cloneOf('node-active-full');
    const backRefSwap = recordAtPath(backRef, ['result', 'report', 'swap']);
    if (backRefSwap === null) throw new Error('node-active-full drift');
    Reflect.set(backRefSwap, 'extraOpaque', backRef);
    expectRejected(backRef);
    const shared: Record<string, unknown> = { note: 'shared acyclic metadata' };
    const sharedClone = cloneOf('node-active-full');
    const sharedSwap = recordAtPath(sharedClone, ['result', 'report', 'swap']);
    const sharedResult = recordAtPath(sharedClone, ['result']);
    if (sharedSwap === null || sharedResult === null) throw new Error('node-active-full drift');
    Reflect.set(sharedSwap, 'extraOpaque', shared);
    Reflect.set(sharedResult, 'extraOpaque', shared);
    const decoded = decodeNodeOutcome(sharedClone);
    expect<unknown>(decoded).toBe(sharedClone);
    expect(recordAtPath(decoded, ['result', 'report', 'swap', 'extraOpaque'])).toBe(shared);
    expect(recordAtPath(decoded, ['result', 'extraOpaque'])).toBe(shared);
  });

  test('accessors, inherited keys and symbol keys are rejected, getters uncalled', () => {
    let getterCalls = 0;
    const accessorClone = cloneOf('node-active-full');
    const report = recordAtPath(accessorClone, ['result', 'report']);
    if (report === null) throw new Error('node-active-full drift');
    Object.defineProperty(report, 'apiUnread', {
      configurable: true,
      enumerable: true,
      get() {
        getterCalls += 1;
        return null;
      },
    });
    expectRejected(accessorClone);
    expect(getterCalls).toBe(0);
    const extraAccessorClone = cloneOf('node-active-full');
    const swap = recordAtPath(extraAccessorClone, ['result', 'report', 'swap']);
    if (swap === null) throw new Error('node-active-full drift');
    Object.defineProperty(swap, 'extraOpaque', {
      configurable: true,
      enumerable: true,
      get() {
        getterCalls += 1;
        return 'opaque';
      },
    });
    expectRejected(extraAccessorClone);
    expect(getterCalls).toBe(0);
    const symbolGetterClone = cloneOf('node-active-full');
    const symbolGetterSwap = recordAtPath(symbolGetterClone, ['result', 'report', 'swap']);
    if (symbolGetterSwap === null) throw new Error('node-active-full drift');
    Object.defineProperty(symbolGetterSwap, Symbol('ghost'), {
      configurable: true,
      enumerable: true,
      get() {
        getterCalls += 1;
        return 'ghost';
      },
    });
    expectRejected(symbolGetterClone);
    expect(getterCalls).toBe(0);
    const inherited = cloneOf('node-active-full');
    const inheritedReport = recordAtPath(inherited, ['result', 'report']);
    const swapBackup = recordAtPath(inherited, ['result', 'report', 'swap']);
    if (inheritedReport === null || swapBackup === null) throw new Error('node-active-full drift');
    Object.setPrototypeOf(inheritedReport, { swap: swapBackup });
    Reflect.deleteProperty(inheritedReport, 'swap');
    expectRejected(inherited);
    const symbolClone = cloneOf('node-active-full');
    const symbolSwap = recordAtPath(symbolClone, ['result', 'report', 'swap']);
    if (symbolSwap === null) throw new Error('node-active-full drift');
    Reflect.set(symbolSwap, Symbol('mystery'), 'opaque');
    expectRejected(symbolClone);
  });

  test('sparse and mixed arrays are rejected', () => {
    const sparse: Array<string> = ['a', 'b', 'c'];
    Reflect.deleteProperty(sparse, '1');
    expectRejected(sparse);
    const madeSparse: Array<unknown> = [];
    madeSparse[2] = 'x';
    expectRejected(madeSparse);
    const mixed: Array<unknown> = ['a', 42, null];
    expectRejected(mixed);
    const event = cancelled();
    if (event.kind !== 'finished') throw new Error('cancelled() gave a non-finished event');
    const outcome = event.outcome;
    if (outcome.status !== 'cancelled') throw new Error('cancelled() gave a different outcome');
    const sparseCleaned: Array<string> = ['g0', 'g1'];
    Reflect.deleteProperty(sparseCleaned, '0');
    Reflect.set(outcome, 'cleaned', sparseCleaned);
    expectRejected(outcome);
    const sparseCauses: Array<string> = ['c0', 'c1'];
    Reflect.deleteProperty(sparseCauses, '1');
    const clone = cloneOf('node-active-full');
    const report = recordAtPath(clone, ['result', 'report']);
    if (report === null) throw new Error('node-active-full drift');
    Reflect.set(report, 'apiUnread', {
      error: {
        causes: sparseCauses,
        code: null,
        fields: {},
        help: null,
        message: 'm',
      },
      kind: 'forbidden',
    });
    expectRejected(clone);
  });

  test('extra JSON, null prototypes and depth-128 chains decode with the pack intact', () => {
    const extras = cloneOf('node-active-full');
    const extrasSwap = recordAtPath(extras, ['result', 'report', 'swap']);
    const extrasResult = recordAtPath(extras, ['result']);
    if (extrasSwap === null || extrasResult === null) throw new Error('node-active-full drift');
    Reflect.set(extrasSwap, 'extraOpaque', { count: 3, note: 'future metadata' });
    Reflect.set(extrasResult, 'extraList', ['opaque', 'values']);
    const decodedExtras = decodeNodeOutcome(extras);
    expect<unknown>(decodedExtras).toBe(extras);
    expect(recordAtPath(decodedExtras, ['result', 'report', 'swap', 'extraOpaque'])).toEqual({
      count: 3,
      note: 'future metadata',
    });
    expect(valueAtPath(decodedExtras, ['result', 'extraList'])).toEqual(['opaque', 'values']);
    const nullProto: Record<string, unknown> = Object.create(null);
    Reflect.set(nullProto, 'note', 'null-prototype metadata');
    const nullProtoClone = cloneOf('node-active-full');
    const nullProtoReport = recordAtPath(nullProtoClone, ['result', 'report']);
    if (nullProtoReport === null) throw new Error('node-active-full drift');
    Reflect.set(nullProtoReport, 'extraOpaque', nullProto);
    const decodedNullProto = decodeNodeOutcome(nullProtoClone);
    expect<unknown>(decodedNullProto).toBe(nullProtoClone);
    expect(recordAtPath(decodedNullProto, ['result', 'report', 'extraOpaque'])).toBe(nullProto);
    let deep: unknown = 'opaque leaf';
    for (let index = 0; index < 128; index += 1) {
      const wrapper: Record<string, unknown> = { nested: deep };
      deep = wrapper;
    }
    const deepClone = cloneOf('node-active-full');
    const deepSwap = recordAtPath(deepClone, ['result', 'report', 'swap']);
    if (deepSwap === null) throw new Error('node-active-full drift');
    Reflect.set(deepSwap, 'extraOpaque', deep);
    const decodedDeep = decodeNodeOutcome(deepClone);
    expect<unknown>(decodedDeep).toBe(deepClone);
    expect<unknown>(recordAt(deepSwap, 'extraOpaque')).toBe(deep);
    for (const id of NODE_IDS) {
      const outcome = pack.node[id];
      expect(decodeNodeOutcome(outcome)).toBe(outcome);
    }
    expect(JSON.stringify(pack.node)).toBe(PACK_NODE_BASELINE);
  });
});
