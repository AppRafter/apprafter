# ADR 0071: Atomic desktop notifier state

## Status

`Accepted` (2026-11-04).

Date: 2026-11-04. ADR for `plan.md` Phase D (sub-phase D.5, the desktop notifier's durable
state). A follow-up of [ADR 0067](0067-desktop-app-and-apprafter-core.md)'s notifier work and
[ADR 0068](0068-target-store-lock.md)'s owner-only file rules. The owner ratified the decision
on 2026-11-04. The decision governs the storage shape only: the notifier runtime that consumes
it is future work, and nothing in this record claims that feature is delivered.

## Context

The desktop notifier keeps two kinds of durable owner-only state per store under the app-data
root: the Inbox — the retained, already-sanitized notification rows with their minted ids,
read flags and dedupe identities — and, per target, the diff engine's checkpoint: the eight
trackers' counters and cursors, carried as the engine's own validated checkpoint bytes.

The Inbox is written as one whole-file durable replacement today. The engine checkpoints are
pure bytes today: no runtime persists them yet. When that runtime arrives, the naive wiring
persisted them in two files, and each ordering has a crash window:

- **Checkpoint first, crash, Inbox second**: the counters move ahead of the rows. The events
  the counters already folded are lost, and their replays after the restart are silently
  absorbed by no row or re-emitted as duplicates.
- **Inbox first, crash, checkpoint second**: the rows move ahead of the counters. The engine
  restarts behind its own rows: the next read re-emits facts the Inbox already carries, and
  the flap episodes re-unread what the person already saw.

Both windows end with the two halves disagreeing — the exact state the store's own strict
validation exists to refuse.

## Decision

One versioned owner-only frame per store commits both halves atomically.

- **One file, one replacement.** The existing `notifier/inbox-<store-key>.json` file gains a
  version 2 frame that carries the retained Inbox rows and every target's saved engine
  observation — the engine checkpoint bytes plus the two caller-owned timestamps (last actual
  check, last contact) — and commits a validated batch of events together with its target's
  observation in ONE durable replacement through the existing replace-durable helper. There is
  no second file and no journal.
- **Whole candidate before the write.** The combined commit validates everything first — every
  append input, and the candidate checkpoint through a fresh engine restore at the target's
  declared positive cadence — and refuses whole before anything is mutated or written.
- **Every check persists.** An observation with an empty event batch still advances its
  checkpoint: the file's state moves with every actual check, not only with emitted events.
- **Reads and edits preserve.** Snapshot, mark, mark-all and plain appends load the combined
  frame and preserve every other target's observation and every read flag; retention pruning
  and the caps never touch the observations.
- **Crash and ambiguity resolve from the actual file.** An interrupted write (before the
  rename) leaves the old frame whole; a possibly-published post-rename error leaves either the
  old or the new frame whole, and the next operation reloads the actual file — a retried batch
  dedupes what arrived, counters never reset, rows never double-count, read rows never
  re-unread.
- **Old files stay readable.** A version 1 Inbox-only file loads strictly as before and is
  upgraded to the combined frame only on a successful mutation; a refused operation never
  rewrites.
- **Strict, fail-closed frames.** The combined frame keeps the exact map-only schema rules:
  a missing, duplicated, unknown or wrong-typed key, a positional array, another store's key,
  a wrong-target or malformed checkpoint, a non-positive epoch or a duplicated target all
  refuse the operation with the file unchanged — corrupt bytes never become a default or empty
  store.
- **Privacy unchanged.** The frame serializes the engine's own checkpoint bytes — the accepted
  checkpoint codecs' output, never a raw report, a free-form diagnostic or a credential — and
  the observation timestamps are caller-owned and required-but-nullable: an explicit null is
  the genuine never-checked/never-contacted answer, a value is the caller's stamp, and a
  missing key refuses. The technical 64 MiB ceiling
  and the Inbox retention and cap rules are retained unchanged.
- **Stale writers refuse.** Each saved observation carries a minimal per-target epoch: a
  commit names the epoch it saw, and a writer whose expectation no longer matches the file
  refuses instead of moving a saved counter backwards. There is no general revision framework.
- **Serialization stays with the caller.** One writer holds the store's exclusive writer lock
  across its operations; the store itself fresh-loads the actual file per operation and updates
  only the intended target's observation and the given events.
- **Target toggles stay separate.** The per-target notification preferences keep their own
  store; the combined frame carries engine observations only.

## Consequences

- The two halves can no longer disagree after a crash: any surviving frame is one whole,
  strictly validated state.
- Every commit rewrites the whole frame — rows and observations together. The cost is the
  full-frame rewrite per persisted check, bounded by the existing ceiling; that cost is
  accepted.
- The file grows with the number of targets that have observations, within the same ceiling;
  the Inbox caps do not bound the observations.
- Existing Inbox-only stores keep working and upgrade on their first successful mutation by
  the new code; a refused operation never upgrades.
- The decision is accepted; the notifier runtime that performs these commits is future work,
  and no shipped feature is claimed.

## Alternatives considered

- **Two files plus a journal.** Rejected: strictly more moving parts — a journal to replay, a
  second recovery path, and a third failure mode — for the same guarantee one frame already
  gives.
- **Two independent writes, checkpoint first or Inbox first.** Rejected: both carry the crash
  window above; neither ordering is correct.

## Owner

Project maintainers (AppRafter core), on the owner's decision of 2026-11-04. Later amendments
go through a follow-up record.

## References

- [ADR 0067](0067-desktop-app-and-apprafter-core.md) — the desktop app and its notifier.
- [ADR 0068](0068-target-store-lock.md) — the target-store lock and the owner-only file rules.
