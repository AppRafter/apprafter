// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Core-fixture pack's selectors (WI-664): pure, typed access to the generated D5 fixtures —
// a closed id per family (`keyof typeof` the pack's own maps, plus exactly two named drilldown
// ids from their own generated packs — `h1-screens`' waiting approvals and `d5-matrix`'s
// second-node top, WI-966's narrow routing exposure; a typo is a compile error), each answering
// a fresh `structuredClone` of the generated value with its generated
// result type. No parsing, no casts, no report building, no health/resource/swap/retention math,
// no clock, no cache and no Tauri: mock data access only. The node family's outcome is a finished
// result to read, not a wire endpoint; the async `node status` signature stays
// `opStartNodeStatus(target): Promise<OpId>` in d5-contracts. There are no notifier or inbox
// selectors: the first Rust-generated pack carries no such data, and none is invented here.

import { D5_MATRIX_FIXTURES } from '../generated/fixtures/d5-matrix';
import { D5_FIXTURES } from '../generated/fixtures/d5-reports';
import { H1_SCREEN_FIXTURES } from '../generated/fixtures/h1-screens';
import type { LiveRead } from '../generated/LiveRead';
import type { NodeStatus } from '../generated/NodeStatus';
import type { Outcome } from '../generated/Outcome';
import type { PlatformReport } from '../generated/PlatformReport';
import type { StatusReport } from '../generated/StatusReport';
import type { TopRead } from '../generated/TopRead';

/** One `status` fixture's id: the pack's own ids, plus the approvals drilldown id (WI-966) —
 * a genuine generated `LiveRead` (`h1-screens`), routed by the same closed-id discipline. */
export type StatusFixtureId = keyof typeof D5_FIXTURES.status | 'status-approvals-pending';
/** One `top` fixture's id: the pack's own ids, plus the multi-node drilldown id (WI-966) —
 * a genuine generated `LiveRead` (`d5-matrix`, the second node `solo-2` included). */
export type TopFixtureId = keyof typeof D5_FIXTURES.top | 'top-multi-node-second-unmeasured';
/** One platform fixture's id, from the pack's own platform map. */
export type PlatformFixtureId = keyof typeof D5_FIXTURES.platform;
/** One node fixture's id, from the pack's own node map. */
export type NodeFixtureId = keyof typeof D5_FIXTURES.node;

/** A fresh clone of the named generated `status` read; the drilldown id reads its own pack. */
export const statusFixture = (id: StatusFixtureId): LiveRead<StatusReport> =>
  id === 'status-approvals-pending'
    ? structuredClone(H1_SCREEN_FIXTURES.status['status-approvals-pending'])
    : structuredClone(D5_FIXTURES.status[id]);

/** A fresh clone of the named generated `top` read; the drilldown id reads its own pack. */
export const topFixture = (id: TopFixtureId): LiveRead<TopRead> =>
  id === 'top-multi-node-second-unmeasured'
    ? structuredClone(D5_MATRIX_FIXTURES.top['top-multi-node-second-unmeasured'])
    : structuredClone(D5_FIXTURES.top[id]);

/** A fresh clone of the named generated platform read. */
export const platformFixture = (id: PlatformFixtureId): LiveRead<PlatformReport> =>
  structuredClone(D5_FIXTURES.platform[id]);

/** A fresh clone of the named generated node answer: a completed Outcome carrying NodeStatus. */
export const nodeOutcome = (id: NodeFixtureId): Outcome<NodeStatus> =>
  structuredClone(D5_FIXTURES.node[id]);
