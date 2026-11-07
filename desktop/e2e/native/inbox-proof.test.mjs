// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// WI-846 focused PURE regressions for the read-only durable decoder (inbox-proof.mjs),
// encoding the reviewer's source facts (GOTCHA-590/NOTE-1628) as executable checks:
// (1) a REAL gap event — event text kind "gap", payload text {from,to,reason}, afterGap
// null, read true — classifies as Gap through the decoded kind tag alone; (2) a non-gap
// event carrying afterGap CONTEXT METADATA stays non-gap (afterGap is never a kind);
// (3) discoverStore returns the REAL store file name; plus the frame's structural
// refusals (version gate, storeKey mismatch, duplicate keyed file, unknown/missing keys).
// OWNED SYNTHETIC temporary files only — no app, no signals, no network, nothing else on
// the machine is touched; the temp root is removed at the end. Run FOCUSED via
// `bun e2e/native/inbox-proof.test.mjs` from desktop/.
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { checkPrivate, decodeStore, discoverStore, snapshotRawStore } from './inbox-proof.mjs';

const HEX = '0123456789abcdef';
const T0 = 1_793_939_134_656; // the reference check stamp (arbitrary fixed millis)
const T1 = T0 + 240_000; // the new check stamp: 240s later — strictly more than 3x60s

const eventText = (kind, foundAt, payload) =>
  JSON.stringify({ version: 1, target: 'native-fixture', kind, foundAt, payload });
const entryText = (entry) => JSON.stringify(entry);
const gapPayload = (from, to, reason) => JSON.stringify({ from, to, reason });

function writeFrame(root, body) {
  const notifier = path.join(root, 'notifier');
  fs.mkdirSync(notifier, { recursive: true, mode: 0o700 });
  const file = path.join(notifier, `inbox-${HEX}.json`);
  fs.writeFileSync(file, `${JSON.stringify(body)}\n`, { mode: 0o600 });
  return file;
}

// The frame under test: one DEGRADED entry (unread, carrying afterGap CONTEXT metadata for
// a closed historical span) and one GAP entry (born read, afterGap null, kind "gap"), plus
// one observation frame. Exactly the shapes the source codec writes.
function frameBody() {
  return {
    version: 2,
    storeKey: HEX,
    nextSequence: 2, // the minted high-water mark (last used sequence), per inbox.rs
    entries: [
      entryText({
        sequence: 1,
        at: T0,
        read: false,
        event: eventText(
          'degraded',
          T0,
          JSON.stringify({
            namespace: 'shop',
            name: 'shop-1',
            source: 'held',
            occurrence: '2026-01-01T00:00:00Z',
            reason: 'AwaitingResourceClaim',
            message: 'Fixture dependency is not ready',
            registration: null,
            namingFailed: false,
          }),
        ),
        afterGap: gapPayload(T0 - 200_000, T0, 'not_running'), // NON-gap context metadata
        registration: null,
        flap: null,
      }),
      entryText({
        sequence: 2,
        at: T1,
        read: true, // a gap row is born read
        event: eventText('gap', T1, gapPayload(T0, T1, 'not_running')),
        afterGap: null,
        registration: null,
        flap: null,
      }),
    ],
    observations: [
      { target: 'native-fixture', epoch: 3, checkpoint: '{}', checkedAt: T1, lastContact: null },
    ],
  };
}

function assert(condition, message) {
  if (!condition) throw new Error(message);
}

const tests = [
  [
    'discoverStore returns the REAL keyed file name and hex',
    (root) => {
      writeFrame(root, frameBody());
      const found = discoverStore(root);
      assert(found !== null, 'discoverStore answered null for an existing keyed file');
      assert(found.name === `inbox-${HEX}.json`, `wrong name: ${found.name}`);
      assert(found.hex === HEX, `wrong hex: ${found.hex}`);
      assert(found.path.endsWith(found.name), `path does not end with the name: ${found.path}`);
      assert(fs.existsSync(found.path), 'discovered path does not exist');
    },
  ],

  [
    'a REAL gap event (kind "gap", afterGap null, born read) classifies as Gap',
    (root) => {
      writeFrame(root, frameBody());
      const snap = decodeStore(root);
      assert(snap !== null, 'decodeStore answered null');
      const gap = snap.entries[1];
      assert(gap.kind === 'gap', `gap kind wrong: ${gap.kind}`);
      assert(gap.read === true, 'the gap row is not born read');
      assert(gap.afterGap === null, 'the gap row carries afterGap metadata');
      assert(gap.eventTarget === 'native-fixture', `gap target wrong: ${gap.eventTarget}`);
      assert(gap.gapBody !== null, 'the gap payload body was not decoded');
      assert(gap.gapBody.from === T0, `gap from wrong: ${gap.gapBody.from}`);
      assert(gap.gapBody.to === T1, `gap to wrong: ${gap.gapBody.to}`);
      assert(gap.gapBody.reason === 'not_running', `gap reason wrong: ${gap.gapBody.reason}`);
      assert(gap.gapBody.to - gap.gapBody.from > 180_000, 'gap span not strictly past 3x60s');
    },
  ],

  [
    'a non-gap event with afterGap CONTEXT metadata stays non-gap',
    (root) => {
      writeFrame(root, frameBody());
      const snap = decodeStore(root);
      const degraded = snap.entries[0];
      assert(degraded.kind === 'degraded', `kind wrong: ${degraded.kind}`);
      assert(degraded.read === false, 'the degraded row should stay unread');
      assert(degraded.afterGap !== null, 'the afterGap context metadata was lost');
      assert(degraded.afterGap.reason === 'not_running', 'afterGap reason wrong');
      assert(degraded.gapBody === null, 'a non-gap row must carry no gap body');
      assert(degraded.eventTarget === 'native-fixture', 'event target wrong');
      assert(snap.entries.length === 2, `entry count wrong: ${snap.entries.length}`);
    },
  ],

  [
    'the frame decodes strictly: version, storeKey, nextSequence, observations',
    (root) => {
      writeFrame(root, frameBody());
      const snap = decodeStore(root);
      assert(snap.version === 2, `version wrong: ${snap.version}`);
      assert(snap.storeKey === HEX, `storeKey wrong: ${snap.storeKey}`);
      assert(snap.nextSequence === 2, `nextSequence wrong: ${snap.nextSequence}`);
      assert(snap.observations.length === 1, 'observation count wrong');
      assert(snap.observations[0].epoch === 3, 'observation epoch wrong');
      assert(snap.observations[0].checkedAt === T1, 'observation checkedAt wrong');
      assert(snap.observations[0].lastContact === null, 'observation lastContact must stay null');
    },
  ],

  [
    'refusals: wrong version, foreign storeKey, duplicate keyed file, unknown key',
    (root) => {
      writeFrame(root, frameBody());
      const refuses = (mutate) => {
        const other = path.join(root, 'probe');
        fs.mkdirSync(other, { recursive: true, mode: 0o700 });
        writeFrame(other, mutate(structuredClone(frameBody())));
        let refused = false;
        try {
          decodeStore(other);
        } catch {
          refused = true;
        }
        assert(refused, `mutated frame was accepted: ${mutate.name ?? 'anonymous'}`);
      };
      refuses((body) => ({ ...body, version: 1 })); // the version gate fires before any key
      refuses((body) => ({ ...body, storeKey: 'ffffffffffffffff' })); // another store's bytes
      refuses((body) => ({ ...body, extra: true })); // unknown root key refuses
      // A second keyed file in the same notifier child refuses the whole discovery.
      const notifier = path.join(root, 'notifier');
      fs.writeFileSync(path.join(notifier, `inbox-ffffffffffffffff.json`), '{}', { mode: 0o600 });
      let refused = false;
      try {
        discoverStore(root);
      } catch {
        refused = true;
      }
      assert(refused, 'two keyed files were accepted by discovery');
    },
  ],

  [
    'evidence hygiene: a written snapshot copy is a private owned 0600 file',
    (root) => {
      const file = writeFrame(root, frameBody());
      const dest = path.join(root, 'snapshot.json');
      fs.copyFileSync(file, dest);
      fs.chmodSync(dest, 0o600);
      const size = checkPrivate(dest);
      assert(size > 0, 'the snapshot copy is empty');
    },
  ],

  [
    'malformed bytes: raw evidence survives byte-identical while decode refuses',
    (root) => {
      const file = writeFrame(root, frameBody());
      fs.writeFileSync(file, '{"version":2,"storeKey":"0123456789abcdef",}', { mode: 0o600 });
      const dest = path.join(root, 'raw-on-failure.json');
      // The RAW copy happens BEFORE any decoding and must be byte-identical to the source.
      const raw = snapshotRawStore(root, dest);
      assert(raw !== null, 'snapshotRawStore answered null for an existing keyed file');
      assert(raw.name === `inbox-${HEX}.json`, `wrong name: ${raw.name}`);
      assert(raw.path.endsWith(raw.name), `path does not end with the name: ${raw.path}`);
      assert(
        fs.readFileSync(dest).equals(fs.readFileSync(file)),
        'the raw evidence copy is not byte-identical to the malformed source',
      );
      assert(checkPrivate(dest) > 0, 'the raw copy is not a valid private 0600 file');
      let refused = false;
      try {
        decodeStore(root);
      } catch {
        refused = true;
      }
      assert(refused, 'decodeStore accepted malformed bytes');
    },
  ],
];

let failed = 0;
const root = fs.mkdtempSync(path.join(os.tmpdir(), 'inbox-proof-test-'));
fs.chmodSync(root, 0o700);
try {
  for (const [index, [name, test]] of tests.entries()) {
    // Each test gets its own unique child directory (by index) so refusals never leak.
    const child = path.join(root, String(index));
    fs.mkdirSync(child, { recursive: true, mode: 0o700 });
    try {
      await test(child);
      console.log(`PASS ${name}`);
    } catch (cause) {
      failed += 1;
      console.log(`FAIL ${name} — ${cause.message}`);
    }
  }
} finally {
  fs.rmSync(root, { recursive: true, force: true });
}
console.log(`inbox-proof regressions: ${tests.length - failed}/${tests.length} passed`);
process.exit(failed > 0 ? 1 : 0);
