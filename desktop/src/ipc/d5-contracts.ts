// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The D.5 read screens' IPC surface, frozen as types only (§4.12, D.5-g): the ten methods the
// shell calls, and the payloads of the four frozen events whose names the generated events file
// holds. The ten commands are LIVE since WI-813 — `api.ts` implements each one against the
// registered command, its command union and `IpcError` carry them, and rejections are the
// usual `IpcError`. The two refusal families stay distinct: a COMMAND refusal (the lock, a
// quitting app, the startup fence, an unowned read id, a cancel) rejects; a READ that failed —
// an unknown target among them — is not a rejection at all, it answers its Core-classified
// reach with no report. This module itself still runs nothing — no invoke, no Channel, no
// registration; `D5Api` remains the pure type declaration of the surface, and no application
// startup path imports this module.
//
// `opStartNodeStatus` keeps the operation lifecycle the desktop already has: it answers an OpId
// to follow with `opSubscribe` and a `Channel<OpEvent>`, and the operation's finished Outcome
// carries the actual NodeStatus. There is no new synchronous node read endpoint and no separate
// NodeLiveRead type. A live read's rejection is an `IpcError` whose error carries the cancelled
// UiError; a failed read is not a rejection at all — it answers with its reach and no report.
import type { INBOX_CHANGED, NAVIGATE, PULSE_CHANGED, WINDOW_VISIBILITY } from './generated/events';
import type { InboxId } from './generated/InboxId';
import type { InboxItem } from './generated/InboxItem';
import type { LiveRead } from './generated/LiveRead';
import type { Navigate } from './generated/Navigate';
import type { NotifierInfo } from './generated/NotifierInfo';
import type { OpId } from './generated/OpId';
import type { PlatformReport } from './generated/PlatformReport';
import type { ReadId } from './generated/ReadId';
import type { StatusReport } from './generated/StatusReport';
import type { TopRead } from './generated/TopRead';
import type { WindowVisibility } from './generated/WindowVisibility';

/**
 * The D.5 read screens' ten methods, signatures only (D.5-g): each read names its target and
 * its own ReadId, and answers the read's LiveRead; the node status read starts an operation
 * whose finished Outcome carries the actual NodeStatus; notifier and inbox keep their generated
 * types. The type api.ts implements — never an implementation itself.
 */
export interface D5Api {
  /** One target's whole status read. */
  clusterStatus(target: string, readId: ReadId): Promise<LiveRead<StatusReport>>;
  /** One target's whole `top` read, buckets and node lines included. */
  clusterTop(target: string, readId: ReadId): Promise<LiveRead<TopRead>>;
  /** One target's platform stack read; `report.stack` is null before a stack is bootstrapped. */
  platformShow(target: string, readId: ReadId): Promise<LiveRead<PlatformReport>>;
  /** Cancel one live read by its id; the answer carries nothing. */
  readCancel(readId: ReadId): Promise<void>;
  /** Start `node status` on one target; follow the OpId through `opSubscribe`/`Channel<OpEvent>`. */
  opStartNodeStatus(target: string): Promise<OpId>;
  /** The notifier's own state and one pulse per target it knows about. */
  notifierInfo(): Promise<NotifierInfo>;
  /** Enable or disable one notifier target; the answer carries nothing. */
  notifierSetTarget(target: string, enabled: boolean): Promise<void>;
  /** The whole inbox, read entries included; takes no target or filter argument. */
  inboxList(): Promise<InboxItem[]>;
  /** Mark the named inbox entries read or unread; ids are the store's own opaque strings. */
  inboxMark(ids: InboxId[], read: boolean): Promise<void>;
  /** Mark every inbox entry read; takes no target argument. */
  inboxMarkAllRead(): Promise<void>;
}

/**
 * What the four frozen events carry, types only. The pulse and inbox hints carry nothing —
 * their screens read `notifierInfo`/`inboxList` when they hear them — never a pushed snapshot;
 * the window's visibility and the shell's navigate carry their generated payloads. The keys are
 * the generated constants' own values through `typeof` of type-only imports: this module imports
 * nothing at runtime.
 */
/** The same type it is given: keeps the hints' `void` payload in a type-parameter position. */
type Same<T> = T;

export type D5EventPayloads = {
  readonly [K in typeof PULSE_CHANGED | typeof INBOX_CHANGED]: Same<void>;
} & {
  readonly [K in typeof WINDOW_VISIBILITY]: WindowVisibility;
} & {
  readonly [K in typeof NAVIGATE]: Navigate;
};
