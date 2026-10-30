// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Core-fixture pack's selectors (WI-664): pure, typed access to the generated D5 fixtures —
// a closed id per family (`keyof typeof` the pack's own maps, never a hand-written union or a
// string), each answering a fresh `structuredClone` of the generated value with its generated
// result type. No parsing, no casts, no report building, no health/resource/swap/retention math,
// no clock, no cache and no Tauri: mock data access only. The node family's outcome is a finished
// result to read, not a wire endpoint; the async `node status` signature stays
// `opStartNodeStatus(target): Promise<OpId>` in d5-contracts. There are no notifier or inbox
// selectors: the first Rust-generated pack carries no such data, and none is invented here.
import { D5_FIXTURES } from '../generated/fixtures/d5-reports';
import type { LiveRead } from '../generated/LiveRead';
import type { NodeStatus } from '../generated/NodeStatus';
import type { Outcome } from '../generated/Outcome';
import type { PlatformReport } from '../generated/PlatformReport';
import type { StatusReport } from '../generated/StatusReport';
import type { TopRead } from '../generated/TopRead';

/** One `status` fixture's id, from the pack's own status map. */
export type StatusFixtureId = keyof typeof D5_FIXTURES.status;
/** One `top` fixture's id, from the pack's own top map. */
export type TopFixtureId = keyof typeof D5_FIXTURES.top;
/** One platform fixture's id, from the pack's own platform map. */
export type PlatformFixtureId = keyof typeof D5_FIXTURES.platform;
/** One node fixture's id, from the pack's own node map. */
export type NodeFixtureId = keyof typeof D5_FIXTURES.node;

/** A fresh clone of the named generated `status` read. */
export const statusFixture = (id: StatusFixtureId): LiveRead<StatusReport> =>
  structuredClone(D5_FIXTURES.status[id]);

/** A fresh clone of the named generated `top` read, the store refusal included. */
export const topFixture = (id: TopFixtureId): LiveRead<TopRead> =>
  structuredClone(D5_FIXTURES.top[id]);

/** A fresh clone of the named generated platform read. */
export const platformFixture = (id: PlatformFixtureId): LiveRead<PlatformReport> =>
  structuredClone(D5_FIXTURES.platform[id]);

/** A fresh clone of the named generated node answer: a completed Outcome carrying NodeStatus. */
export const nodeOutcome = (id: NodeFixtureId): Outcome<NodeStatus> =>
  structuredClone(D5_FIXTURES.node[id]);
