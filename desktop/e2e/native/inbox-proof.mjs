// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// WI-846 read-only durable-store decoder + evidence snapshotter. Decodes the app's private
// version 2 store frame EXACTLY as notifier/{inbox_codec,observation_codec,inbox_entry_codec}.rs
// specify: root = exactly {version, storeKey, nextSequence, entries, observations}; entries =
// ORIGINAL per-entry JSON texts ({sequence, at, read, event, afterGap, registration[, flap]} —
// flap absent only on WI-791-format rows); observations = strict five-key frames {target,
// epoch, checkpoint, checkedAt, lastContact} with required-nullable stamps. The event text is
// decoded as the record codec's RootV1 map (GOTCHA-590): exactly {version, target, kind,
// foundAt, payload}, version 1 — the frozen `kind` tag ('gap') is the ONLY gap discriminator;
// for kind 'gap' the payload text is exactly {from, reason, to}. afterGap is NON-GAP context
// metadata (attached to non-gap rows) and never a kind indicator. READ-ONLY: no app writes,
// no chmod, no healing; the only writes are evidence COPIES into the caller's owned evidence
// folder. A structural refusal throws with fatal=true (bounded waits never retry it); a
// missing store file is the legitimate empty state and answers null. Duplicate JSON keys are
// the one product refusal this JSON.parse-based harness reader cannot see — the app itself
// refuses them on load, so a duplicated key can only ever re-decode the last value here.
import fs from 'node:fs';
import path from 'node:path';

const NAME = /^inbox-([0-9a-f]{16})\.json$/;
const FRAME_KEYS = ['entries', 'nextSequence', 'observations', 'storeKey', 'version'];
const OBS_KEYS = ['checkpoint', 'checkedAt', 'epoch', 'lastContact', 'target'];
const ENTRY_KEYS = ['afterGap', 'at', 'event', 'read', 'registration', 'sequence'];
const FLAP_KEYS = ['episodeCount', 'firstAt', 'maxOccurrences', 'minOccurrences', 'open'];
const EVENT_KEYS = ['foundAt', 'kind', 'payload', 'target', 'version'];

const fail = (what, detail) => {
  const error = new Error(`durable store ${what}: ${detail}`);
  error.fatal = true; // a structural refusal is concrete; waitFor must never retry it
  return error;
};
const isCount = (v) => typeof v === 'number' && Number.isSafeInteger(v) && v >= 0;
const sorted = (keys) => JSON.stringify([...keys].sort());

function exactKeys(value, keys, what) {
  if (value === null || typeof value !== 'object' || Array.isArray(value)) {
    throw fail(what, 'not a JSON map');
  }
  const got = Object.keys(value);
  if (sorted(got) !== sorted(keys)) throw fail(what, `keys ${sorted(got)} !== ${sorted(keys)}`);
  return value;
}

/** The required-nullable stamp: a MISSING key refuses upstream; an explicit null is a value. */
const stamp = (value, what) => {
  if (value === null) return null;
  if (!isCount(value)) throw fail(what, `stamp is neither null nor a safe count: ${value}`);
  return value;
};

function gapOf(text, what) {
  let gap;
  try {
    gap = JSON.parse(text);
  } catch {
    throw fail(what, 'afterGap is not JSON text');
  }
  exactKeys(gap, ['from', 'reason', 'to'], `${what} afterGap`);
  if (!isCount(gap.from) || !isCount(gap.to) || gap.from >= gap.to) {
    throw fail(what, `backwards or untyped gap span ${gap.from}..${gap.to}`);
  }
  if (typeof gap.reason !== 'string') throw fail(what, 'gap reason is not a string');
  return { from: gap.from, reason: gap.reason, to: gap.to };
}

function flapOf(value, what) {
  if (value === undefined || value === null) return null; // absent = WI-791 row; null = plain
  const flap = exactKeys(value, FLAP_KEYS, `${what} flap`);
  for (const key of ['episodeCount', 'firstAt', 'minOccurrences', 'maxOccurrences']) {
    if (!isCount(flap[key])) throw fail(what, `flap ${key} is not a safe count`);
  }
  if (typeof flap.open !== 'boolean') throw fail(what, 'flap open is not a boolean');
  return { ...flap };
}

/**
 * The record-codec RootV1 event text (GOTCHA-590): exactly the five camelCase keys
 * {version, target, kind, foundAt, payload}, version gated at 1, target/kind/payload strings,
 * foundAt a safe count. The frozen `kind` tag — 'gap' for gap events — solely selects the
 * payload family: for kind 'gap' the payload text is exactly {from, reason, to} (parsed via
 * the same strict gap shape as afterGap); for every other kind the payload stays unparsed.
 */
function eventOf(text, what) {
  let raw;
  try {
    raw = JSON.parse(text);
  } catch {
    throw fail(what, 'event is not JSON text');
  }
  const event = exactKeys(raw, EVENT_KEYS, `${what} event`);
  if (event.version !== 1) {
    throw fail(what, `event version ${JSON.stringify(event.version)} !== 1`);
  }
  if (typeof event.target !== 'string' || typeof event.kind !== 'string') {
    throw fail(what, 'event target/kind are not strings');
  }
  if (typeof event.payload !== 'string') throw fail(what, 'event payload is not a string');
  if (!isCount(event.foundAt)) throw fail(what, 'event foundAt is not a safe count');
  return {
    version: 1,
    target: event.target,
    kind: event.kind,
    foundAt: event.foundAt,
    payload: event.payload,
    gapBody: event.kind === 'gap' ? gapOf(event.payload, `${what} event payload`) : null,
  };
}

function entryOf(text, index) {
  const what = `entry ${index}`;
  if (typeof text !== 'string') throw fail(what, 'is not a JSON text');
  let raw;
  try {
    raw = JSON.parse(text);
  } catch {
    throw fail(what, 'is not JSON');
  }
  const got = Object.keys(raw ?? {});
  for (const key of ENTRY_KEYS) if (!got.includes(key)) throw fail(what, `missing ${key}`);
  for (const key of got)
    if (key !== 'flap' && !ENTRY_KEYS.includes(key)) {
      throw fail(what, `unknown key ${key}`);
    }
  if (!isCount(raw.sequence) || !isCount(raw.at)) throw fail(what, 'sequence/at not safe counts');
  if (typeof raw.read !== 'boolean') throw fail(what, 'read is not a boolean');
  if (typeof raw.event !== 'string') throw fail(what, 'event is not a string (opaque text)');
  if (raw.registration !== null && typeof raw.registration !== 'string') {
    throw fail(what, 'registration is neither null nor a string');
  }
  const event = eventOf(raw.event, what);
  return {
    sequence: raw.sequence,
    at: raw.at,
    read: raw.read,
    event: raw.event, // the ORIGINAL event text, carried verbatim for before/after comparison
    kind: event.kind, // the ONLY gap discriminator (GOTCHA-590): 'gap' vs every other tag
    eventTarget: event.target,
    eventFoundAt: event.foundAt,
    gapBody: event.gapBody, // decoded ONLY for kind 'gap': {from, reason, to}
    afterGap: raw.afterGap === null ? null : gapOf(raw.afterGap, what), // non-gap metadata
    registration: raw.registration,
    flap: flapOf(raw.flap, what),
  };
}

function observationOf(raw, index) {
  const what = `observation ${index}`;
  const obs = exactKeys(raw, OBS_KEYS, what);
  if (!isCount(obs.epoch) || obs.epoch === 0) throw fail(what, 'epoch is not a positive count');
  if (typeof obs.target !== 'string' || typeof obs.checkpoint !== 'string') {
    throw fail(what, 'target/checkpoint are not strings');
  }
  return {
    target: obs.target,
    epoch: obs.epoch,
    checkpoint: obs.checkpoint, // opaque engine checkpoint text, carried verbatim
    checkedAt: stamp(obs.checkedAt, `${what} checkedAt`),
    lastContact: stamp(obs.lastContact, `${what} lastContact`),
  };
}

/** The one `notifier/inbox-<16 lower-hex>.json` under dataRoot, or null while absent. */
export function discoverStore(dataRoot) {
  let names;
  try {
    names = fs.readdirSync(path.join(dataRoot, 'notifier'));
  } catch (cause) {
    if (cause.code === 'ENOENT') return null;
    throw cause;
  }
  const matches = names.flatMap((name) => {
    const match = NAME.exec(name);
    return match === null ? [] : [{ name, hex: match[1] }];
  });
  if (matches.length > 1) {
    throw fail('discovery', `expected exactly one keyed file, got ${matches.length}`);
  }
  return matches.length === 0
    ? null
    : {
        path: path.join(dataRoot, 'notifier', matches[0].name),
        name: matches[0].name, // the REAL file name — evidence, never an undefined guess
        hex: matches[0].hex,
      };
}

/** Strict version 2 decode of the app-written store; null while no store file exists. */
export function decodeStore(dataRoot) {
  const file = discoverStore(dataRoot);
  if (file === null) return null;
  let raw;
  try {
    raw = JSON.parse(fs.readFileSync(file.path, 'utf8'));
  } catch (cause) {
    throw fail('root', `unreadable bytes: ${cause.message}`);
  }
  const frame = exactKeys(raw, FRAME_KEYS, 'root');
  if (frame.version !== 2) throw fail('root', `version ${JSON.stringify(frame.version)} !== 2`);
  if (frame.storeKey !== file.hex) {
    throw fail('root', `storeKey ${JSON.stringify(frame.storeKey)} !== file ${file.hex}`);
  }
  if (!isCount(frame.nextSequence)) throw fail('root', 'nextSequence is not a safe count');
  if (!Array.isArray(frame.entries) || !Array.isArray(frame.observations)) {
    throw fail('root', 'entries/observations are not arrays');
  }
  return {
    file,
    version: 2,
    storeKey: frame.storeKey,
    nextSequence: frame.nextSequence,
    entries: frame.entries.map(entryOf),
    observations: frame.observations.map(observationOf),
  };
}

/** One evidence file must stay a private owned 0600 regular file; answers its size. */
export function checkPrivate(p) {
  const stat = fs.statSync(p);
  if (!stat.isFile() || stat.uid !== process.getuid() || (stat.mode & 0o777) !== 0o600) {
    throw new Error(`evidence ${p}: not a private owned 0600 regular file`);
  }
  return stat.size;
}

/** COPY the source bytes into the owned evidence folder; the source is never touched. */
export function snapshotFile(src, dest) {
  fs.copyFileSync(src, dest);
  fs.chmodSync(dest, 0o600); // umask-independent, like the CLI's owner-only writes
  return checkPrivate(dest);
}

/**
 * COPY the store's RAW bytes BEFORE any decoding (NOTE1630): discover the keyed file under
 * dataRoot, snapshot its exact bytes to destination (0600), and answer the discovered
 * metadata — or null while no store file exists. NEVER decodes: a malformed store still
 * leaves byte-identical raw evidence, and a decode refusal never heals app data.
 */
export function snapshotRawStore(dataRoot, destination) {
  const found = discoverStore(dataRoot);
  if (found === null) return null;
  snapshotFile(found.path, destination);
  return found;
}
