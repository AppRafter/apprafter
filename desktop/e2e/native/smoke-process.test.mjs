// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// WI-837 owned-helper regressions (smoke-process.test.mjs), run FOCUSED via
// `bun e2e/native/smoke-process.test.mjs` from desktop/ (bun test ignores e2e/** by design).
// Covers waitFor's false-then-true semantics, stopGroup's fd-closure/no-signal guarantees
// on an invalid pid, a recorded spawn failure and a non-ESRCH probe error, and (WI-843) the
// launch-wrapper/pidfile contract: the wrapper records $$ then execs the shell-quoted real
// binary with argv preserved, and parsePid accepts only positive safe integers. process.kill
// is STUBBED for every call — no apps, no Xvfb, no host processes, no real signals are ever
// sent. The temporary log fd lives under the owned .artifacts base and is removed at the end.
import fs from 'node:fs';
import path from 'node:path';
import { appWrapperScript, parsePid } from './native-session.mjs';
import { stopGroup, waitFor } from './smoke-process.mjs';

const ARTIFACTS = path.join(import.meta.dir, '.artifacts');
const LOG = path.join(ARTIFACTS, 'helper-test.log');
const ESRCH = Object.assign(new Error('no such process'), { code: 'ESRCH' });
const EPERM = Object.assign(new Error('operation not permitted'), { code: 'EPERM' });

// The stub records every call and never touches the host; `probe` answers the liveness
// probes (signal 0) the way each test needs. Restored in the outer finally.
const realKill = process.kill;
let killCalls = [];
let probe = 'gone'; // 'gone' | 'alive' | 'error'
process.kill = (pid, signal) => {
  killCalls.push([pid, signal]);
  if (signal === 0) {
    if (probe === 'gone') throw ESRCH;
    if (probe === 'error') throw EPERM;
  }
  return true;
};

function assert(condition, message) {
  if (!condition) throw new Error(message);
}

function assertThrows(what, fn) {
  try {
    fn();
  } catch {
    return;
  }
  throw new Error(`${what}: did not throw`);
}

async function waitForRetriesFalse() {
  let calls = 0;
  const step = () => {
    calls += 1;
    return calls < 3 ? false : { ok: true };
  };
  const result = await waitFor(step, 1_000, 'probe');
  assert(
    JSON.stringify(result) === '{"ok":true}',
    `non-false result mangled: ${JSON.stringify(result)}`,
  );
  assert(calls === 3, `expected 3 calls, saw ${calls}`);
}

async function waitForTimesOutOnFalse() {
  let calls = 0;
  const step = () => {
    calls += 1;
    return false;
  };
  let message = null;
  try {
    await waitFor(step, 50, 'never-true');
  } catch (cause) {
    message = cause.message;
  }
  assert(message !== null, 'waitFor resolved although the value stayed false');
  assert(message.startsWith('timed out waiting for never-true'), `wrong timeout error: ${message}`);
  assert(calls > 1, `expected retries before the timeout, saw ${calls}`);
}

async function stopGroupInvalidPid() {
  killCalls = [];
  const fd = fs.openSync(LOG, 'a');
  let message = null;
  try {
    await stopGroup({ pid: Number.NaN, fd, error: new Error('spawn boom') });
  } catch (cause) {
    message = cause.message;
  }
  assert(message !== null, 'stopGroup passed silently on an invalid pid');
  assert(
    /cleanup failed: .*invalid group pid.*spawn error: spawn boom/.test(message),
    `aggregate error wrong: ${message}`,
  );
  assert(killCalls.length === 0, `signalled despite an invalid pid: ${JSON.stringify(killCalls)}`);
  assertThrows('log fd', () => fs.closeSync(fd)); // closed unconditionally
}

async function stopGroupSpawnFailureNoSignal() {
  killCalls = [];
  probe = 'gone';
  const fd = fs.openSync(LOG, 'a');
  let message = null;
  try {
    await stopGroup({ pid: 42_424, fd, error: new Error('spawn boom') });
  } catch (cause) {
    message = cause.message;
  }
  assert(message !== null, 'stopGroup passed silently on a spawn failure');
  assert(
    /cleanup failed: .*spawn error: spawn boom/.test(message),
    `aggregate error wrong: ${message}`,
  );
  const signalled = killCalls.filter(([, signal]) => signal !== 0);
  assert(signalled.length === 0, `signalled a failed spawn: ${JSON.stringify(signalled)}`);
  assertThrows('log fd', () => fs.closeSync(fd));
}

async function stopGroupProbeErrorAggregated() {
  killCalls = [];
  probe = 'error';
  const fd = fs.openSync(LOG, 'a');
  let message = null;
  try {
    await stopGroup({ pid: 42_424, fd, error: null });
  } catch (cause) {
    message = cause.message;
  }
  assert(message !== null, 'stopGroup passed silently on a probe error');
  assert(/cleanup failed: .*unexpected: .*/.test(message), `aggregate error wrong: ${message}`);
  const signalled = killCalls.filter(([_pid, signal]) => signal !== 0);
  assert(
    signalled.length === 0,
    `real signals sent despite the probe error: ${JSON.stringify(signalled)}`,
  );
  assertThrows('log fd', () => fs.closeSync(fd));
}

/** WI-843: the wrapper's whole contract, with a hostile quote in the binary path. */
function wrapperScriptContract() {
  const script = appWrapperScript('/bin/sh', "/opt/my'app/binary", '/owned/dir/app.pid');
  const lines = script.split('\n');
  assert(lines[0] === '#!/bin/sh', `shebang wrong: ${lines[0]}`);
  assert(lines[1] === 'umask 077', `umask line wrong: ${lines[1]}`);
  assert(
    lines[2] === `printf '%s\\n' "$$" > '/owned/dir/app.pid'`,
    `pidfile line wrong: ${lines[2]}`,
  );
  assert(lines[3] === `exec '/opt/my'\\''app/binary' "$@"`, `exec line wrong: ${lines[3]}`);
  assert(lines.length === 5 && lines[4] === '', `unexpected trailing content: ${lines[4]}`);
}

/** WI-843: only a positive safe integer is an app pid; everything else is a retryable false. */
function parsePidPositiveOnly() {
  const junk = ['', '  ', 'abc', '12x', '-7', '0', '00', '9'.repeat(30), null, 42, undefined];
  for (const value of junk) {
    assert(parsePid(value) === false, `accepted junk pid: ${JSON.stringify(value)}`);
  }
  assert(parsePid('4242\n') === 4242, 'rejected a plain positive pid');
  assert(parsePid(' 4242 ') === 4242, 'rejected a padded positive pid');
}

const tests = [
  ['waitFor retries false then passes non-false', waitForRetriesFalse],
  ['waitFor times out on a value that stays false', waitForTimesOutOnFalse],
  ['stopGroup invalid pid: record, no signal, close fd', stopGroupInvalidPid],
  ['stopGroup spawn failure: no signal, close fd', stopGroupSpawnFailureNoSignal],
  ['stopGroup non-ESRCH probe error: aggregate, close fd', stopGroupProbeErrorAggregated],
  ['wrapper script: shebang/umask/record $$ /exec quoted binary', wrapperScriptContract],
  ['parsePid accepts only positive safe integers', parsePidPositiveOnly],
];

let failed = 0;
try {
  fs.mkdirSync(ARTIFACTS, { recursive: true });
  for (const [name, test] of tests) {
    try {
      await test();
      console.log(`PASS ${name}`);
    } catch (cause) {
      failed += 1;
      console.log(`FAIL ${name} — ${cause.message}`);
    }
  }
} finally {
  process.kill = realKill;
  try {
    fs.unlinkSync(LOG);
  } catch {
    /* already cleaned */
  }
}
console.log(`helper regressions: ${tests.length - failed}/${tests.length} passed`);
if (failed > 0) process.exit(1);
