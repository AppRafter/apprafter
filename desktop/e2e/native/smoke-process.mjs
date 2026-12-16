// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// WI-837 native smoke — owned process-group spawn/cleanup (smoke-process.mjs).
// One private-DBus launch: xvfb-run -a (owned 1280x800 display) → dbus-run-session (an own
// session bus for this attempt's children only, never the host bus) → tauri-driver. The group
// is detached, so TERM/KILL can reach Xvfb, dbus-run-session, tauri-driver, WebKitWebDriver
// and the app as one unit. Cleanup probes the GROUP's lifetime (kill(-pid, 0)), independent
// of the leader's exit, is bounded (TERM → wait → KILL → wait), and FAILS EXPLICITLY when the
// group survives, when a kill/close errors, or when the spawn itself failed — never silent.
import { spawn } from 'node:child_process';
import fs from 'node:fs';

const TERM = ['SIGTERM', 5_000];
const KILL = ['SIGKILL', 5_000];

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/**
 * Bounded retry for readiness/lifecycle predicates: `step` is re-run until it resolves to
 * anything other than `false` (element ids, objects pass through untouched), a fulfilled
 * `false` is treated as a retryable failure, and a thrown `fatal` error escapes at once —
 * everything else is retried until the bound, then one aggregated timeout error is thrown.
 */
export async function waitFor(step, timeoutMs, what, intervalMs = 250) {
  const end = Date.now() + timeoutMs;
  for (;;) {
    let cause = null;
    try {
      const result = await step();
      if (result !== false) return result;
      cause = new Error('false');
    } catch (caught) {
      if (caught.fatal === true) throw caught;
      cause = caught;
    }
    if (Date.now() > end) throw new Error(`timed out waiting for ${what}: ${cause.message}`);
    await sleep(intervalMs);
  }
}

/**
 * Spawn the driver group and return `{ child, pid, fd, error }`. The log fd stays open for the
 * group's lifetime; `error` captures async spawn failures (the caller fail-fasts on it). A
 * synchronous spawn failure closes the fd and throws — no bare half-owned launch.
 */
export function startDriverGroup(port, env, log) {
  const fd = fs.openSync(log, 'a');
  const inner = ['tauri-driver', '--port', String(port)];
  const argv = [
    'xvfb-run',
    '-a',
    '-s',
    '-screen 0 1280x800x24',
    '--',
    'dbus-run-session',
    '--',
    ...inner,
  ];
  let child;
  try {
    child = spawn(argv[0], argv.slice(1), { detached: true, stdio: ['ignore', fd, fd], env });
  } catch (cause) {
    fs.closeSync(fd);
    throw new Error(`driver spawn failed: ${cause.message}`);
  }
  const group = { child, pid: child.pid, fd, error: null };
  child.on('error', (cause) => {
    group.error = cause;
  });
  return group;
}

/** True while the owned process GROUP exists — regardless of the leader's exit. */
function groupAlive(group) {
  try {
    process.kill(-group.pid, 0);
    return true;
  } catch (cause) {
    if (cause.code === 'ESRCH') return false;
    throw cause;
  }
}

/**
 * Bounded TERM → wait → KILL → wait against the whole group, then a final liveness probe.
 * Only a finite positive integer pid is ever signalled; an invalid pid (with any recorded
 * spawn error) is recorded and signalled with nothing. ALL probing, signalling and error
 * aggregation sit inside the try — the fd closure runs in the UNCONDITIONAL finally — and
 * every failure is aggregated into one `cleanup failed` error AFTER the closure. Never
 * passes silently.
 */
export async function stopGroup(group) {
  const failures = [];
  try {
    if (!Number.isInteger(group.pid) || !Number.isFinite(group.pid) || group.pid <= 0) {
      failures.push(`invalid group pid: ${String(group.pid)}`);
    } else {
      for (const [signal, ms] of [TERM, KILL]) {
        if (!groupAlive(group)) break;
        try {
          process.kill(-group.pid, signal);
        } catch (cause) {
          if (cause.code !== 'ESRCH') failures.push(`${signal}: ${cause.message}`);
        }
        const end = Date.now() + ms;
        while (groupAlive(group) && Date.now() < end) await sleep(100);
      }
      if (groupAlive(group)) failures.push(`group ${group.pid} alive after ${KILL[0]}`);
    }
    if (group.error !== null) failures.push(`spawn error: ${group.error.message}`);
  } catch (cause) {
    failures.push(`unexpected: ${cause.message}`);
  } finally {
    if (group.fd !== null) {
      try {
        fs.closeSync(group.fd);
      } catch (cause) {
        failures.push(`fd close: ${cause.message}`);
      }
      group.fd = null;
    }
  }
  if (failures.length > 0) throw new Error(`cleanup failed: ${failures.join('; ')}`);
}
