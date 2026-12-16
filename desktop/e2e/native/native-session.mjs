// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// WI-843 guarded native session — WebDriver mechanics extracted mechanically from the
// accepted WI-837 smoke so upcoming scenarios become thin consumers. One always-private-DBus
// launch per session: the same owned-0700 fixture guard inside native/.artifacts, exactly the
// four APPRAFTER* env vars, canonical binary, strict status.ready === true, fulfilled-false
// retries, bounded requests, WebDriver DOM commands only. The W3C application capability
// points at a per-session 0700 wrapper under the owned fixture root that records its own $$
// into a unique 0600 pidfile then execs the real compiled binary (argv preserved) — the
// recorded pid is the actual Tauri app, never the driver's. close() deletes the session, runs
// the accepted group cleanup, then proves that pid is gone via bounded kill(pid, 0) — no
// broad probes, no arbitrary signals. Importing this module does nothing.
import fs from 'node:fs';
import net from 'node:net';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { startDriverGroup, stopGroup, waitFor } from './smoke-process.mjs';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const BASE = path.join(HERE, '.artifacts'); // the only owned fixture base; no launches outside
const B = { ready: 30_000, session: 30_000, element: 20_000, request: 10_000 };
const W3C_ELEMENT = 'element-6066-11e4-a52e-4f735466cecf';
const UNLOCK_BUTTON = 'button[aria-label="Unlock"]';
const ENTER = '\uE007';

/** Only the four fixture variables are added; HOME/PATH are never overridden. */
function fixtureEnv(fixture, password) {
  return {
    ...process.env,
    APPRAFTER_CONFIG_DIR: fixture.store,
    APPRAFTER_DESKTOP_DATA_DIR: fixture.data,
    APPRAFTER_SANDBOX: fixture.store, // path-list semantics; the store is its own fence root
    APPRAFTER_DESKTOP_TEST_PASSWORD: password,
  };
}

/** First executable `name` on the (devshell) PATH, or null. */
export function onPath(name) {
  for (const dir of (process.env.PATH ?? '').split(':')) {
    const full = path.join(dir, name);
    try {
      fs.accessSync(full, fs.constants.X_OK);
      return full;
    } catch {
      /* next dir */
    }
  }
  return null;
}

function freePort() {
  return new Promise((resolve, reject) => {
    const server = net.createServer();
    server.once('error', reject);
    server.listen(0, '127.0.0.1', () => {
      const { port } = server.address();
      server.close(() => resolve(port));
    });
  });
}

async function request(base, method, tail, body, timeoutMs = B.request) {
  // WebKitWebDriver parses every POST body as JSON: a bodyless POST sends `{}`.
  const sent = body === undefined ? (method === 'POST' ? '{}' : undefined) : JSON.stringify(body);
  const res = await fetch(base + tail, {
    method,
    body: sent,
    headers: sent === undefined ? undefined : { 'content-type': 'application/json' },
    signal: AbortSignal.timeout(timeoutMs),
  });
  const value = (await res.json().catch(() => ({ value: null })))?.value;
  if (!res.ok) {
    const error = new Error(value?.message ?? `WebDriver ${method} ${tail} -> HTTP ${res.status}`);
    error.name = value?.error ?? 'WebDriverError';
    throw error;
  }
  return value;
}

function elementId(value) {
  const id = value?.[W3C_ELEMENT] ?? value?.ELEMENT;
  if (id === undefined) throw new Error(`no element id in answer: ${JSON.stringify(value)}`);
  return id;
}

/**
 * The wrapper's whole contract: devshell shebang, private umask, record $$ (the pid that
 * survives the exec) into the owned 0600 pidfile, then exec the real binary, argv preserved.
 */
export function appWrapperScript(sh, binary, pidFile) {
  const quote = (value) => `'${value.replaceAll("'", `'\\''`)}'`;
  return [
    `#!${sh}`,
    'umask 077',
    `printf '%s\\n' "$$" > ${quote(pidFile)}`,
    `exec ${quote(binary)} "$@"`,
    '',
  ].join('\n');
}

/** Only a positive safe integer counts as an app pid; anything else stays a retryable false. */
export function parsePid(raw) {
  if (typeof raw !== 'string') return false;
  const text = raw.trim();
  if (!/^\d+$/.test(text)) return false;
  const value = Number(text);
  return Number.isSafeInteger(value) && value > 0 ? value : false;
}

/** The owned pidfile read: not-yet-written or junk stays a retryable false for waitFor. */
function pidFrom(file) {
  try {
    return parsePid(fs.readFileSync(file, 'utf8'));
  } catch {
    return false;
  }
}

/**
 * The ONE app-launch gate, before the single always-private-DBus launch: canonical 0700
 * root/store/data owned by this uid and contained in the owned .artifacts base (realpath
 * rejects symlink escapes), a canonical regular binary, and exactly the four fixture vars at
 * those canonical paths. Anything else is refused before a child spawns.
 */
function guard(ctx, port) {
  const base = fs.realpathSync(BASE);
  const uid = process.getuid();
  const inside = (dir, parent) => dir === parent || dir.startsWith(`${parent}${path.sep}`);
  for (const [name, dir, parent] of [
    ['root', ctx.fixture.root, base],
    ['store', ctx.fixture.store, ctx.fixture.root],
    ['data', ctx.fixture.data, ctx.fixture.root],
  ]) {
    const stat = fs.statSync(dir);
    if (
      !stat.isDirectory() ||
      (stat.mode & 0o777) !== 0o700 ||
      stat.uid !== uid ||
      !inside(dir, parent)
    ) {
      throw new Error(`fixture ${name}: must be a 0700 dir of uid ${uid} inside its owned parent`);
    }
  }
  if (!fs.statSync(ctx.application).isFile()) {
    throw new Error('application does not canonicalize to a regular file');
  }
  const expect = {
    APPRAFTER_CONFIG_DIR: ctx.fixture.store,
    APPRAFTER_DESKTOP_DATA_DIR: ctx.fixture.data,
    APPRAFTER_SANDBOX: ctx.fixture.store, // path-list semantics; the store is its own fence root
    APPRAFTER_DESKTOP_TEST_PASSWORD: ctx.password,
  };
  const got = Object.keys(ctx.env)
    .filter((key) => key.startsWith('APPRAFTER'))
    .sort();
  if (got.join() !== Object.keys(expect).sort().join()) {
    throw new Error(`expected exactly four fixture vars, got: ${got.join(', ')}`);
  }
  for (const [key, value] of Object.entries(expect)) {
    if (ctx.env[key] !== value) throw new Error(`fixture env ${key} is not canonical`);
  }
  return startDriverGroup(port, ctx.env, path.join(ctx.fixture.root, 'driver.log'));
}

/**
 * One gated native session: guard → private-DBus driver group → owned wrapper + pidfile →
 * W3C session over the wrapper → wait for the app's own pid. Returns focused DOM ops
 * (query/find/text/gone/enterUnlock/capture/close) plus pid evidence fields. Failures before
 * the ops are returned still run the accepted group cleanup; close() is the caller's one
 * cleanup path after that. No retry: a failed launch is a concrete failure.
 */
export async function startNativeSession({ application, fixture, password }) {
  if (!fixture?.root || !fixture?.store || !fixture?.data) {
    throw new Error('startNativeSession requires fixture: { root, store, data }');
  }
  if (typeof application !== 'string' || typeof password !== 'string') {
    throw new Error('startNativeSession requires string application and password');
  }
  const ctx = {
    application: fs.realpathSync(application),
    fixture: {
      root: fs.realpathSync(fixture.root),
      store: fs.realpathSync(fixture.store),
      data: fs.realpathSync(fixture.data),
    },
    password,
  };
  ctx.env = fixtureEnv(ctx.fixture, password);
  const port = await freePort();
  const base = `http://127.0.0.1:${port}`;
  const group = guard(ctx, port); // throws before any child spawns on a gate failure
  let session = null;
  let pid = null;
  let wrapper = null;
  let pidFile = null;
  const q = (method, tail, body, timeoutMs) =>
    request(base, method, `/session/${session}${tail}`, body, timeoutMs);
  const search = (selector) => q('POST', '/element', { using: 'css selector', value: selector });
  const find = (selector, timeoutMs = B.element) =>
    waitFor(() => search(selector).then(elementId), timeoutMs, selector);
  const text = (id) => q('GET', `/element/${id}/text`).then((t) => t.trim());
  // Resolves true only when the selector no longer resolves; a fulfilled false is retried by
  // waitFor and can never pass as success.
  const gone = (selector, timeoutMs = B.element) =>
    waitFor(
      async () => {
        try {
          await search(selector);
        } catch (cause) {
          if (cause.name === 'no such element') return true;
          throw cause;
        }
        return false;
      },
      timeoutMs,
      selector,
    );
  // Enter unlock: the Unlock button's enabled state first (still-disabled retries), then the
  // form's own Enter path — no click is claimed, only this Enter is sent.
  const enterUnlock = async (field) => {
    const unlock = await find(UNLOCK_BUTTON);
    const enabled = () => q('GET', `/element/${unlock}/property/disabled`).then((v) => v === false);
    await waitFor(enabled, B.element, 'Unlock button enabled');
    await q('POST', `/element/${field}/value`, { text: ENTER });
  };
  const capture = () =>
    q('GET', '/screenshot').then((b64) =>
      fs.writeFileSync(path.join(ctx.fixture.root, 'screenshot.png'), Buffer.from(b64, 'base64')),
    );
  // Bounded kill(pid, 0) probe for THIS known owned pid only — never a ps/pgrep/host probe.
  const probe = () => {
    try {
      process.kill(pid, 0);
      return true;
    } catch (cause) {
      if (cause.code === 'ESRCH') return false;
      throw cause;
    }
  };
  const appAlive = () => {
    if (!probe()) throw new Error(`app pid ${pid} is not alive during its session`);
    return true;
  };
  const close = async () => {
    if (session) await q('DELETE', '', undefined, 5_000).catch(() => {}); // the kill owns the rest
    await stopGroup(group); // accepted cleanup; its `cleanup failed` error throws through
    await waitFor(async () => !probe(), B.element, `app pid ${pid} to be gone after cleanup`);
    return { pidGone: true };
  };
  try {
    // Strict readiness: THROWS unless status.ready === true (spawn failures are fatal);
    // waitFor retries the throw until the driver is ready or the bound expires.
    const ready = () => {
      if (group.error !== null) {
        const error = new Error(`driver spawn failed: ${group.error.message}`);
        error.fatal = true;
        throw error;
      }
      return request(base, 'GET', '/status', undefined, 2_000).then((status) => {
        if (status?.ready !== true) {
          throw new Error(`driver not ready: ${status?.message ?? JSON.stringify(status)}`);
        }
        return status;
      });
    };
    await waitFor(ready, B.ready, 'tauri-driver /status ready=true');
    // Per-session private launch shim inside the owned fixture root: a unique 0700 dir with
    // a 0700 wrapper and a 0600 pidfile — nothing fixture-unscoped, no CLI-chosen root.
    const sh = onPath('sh');
    if (sh === null) throw new Error('sh not found on the devshell PATH');
    const launchDir = fs.mkdtempSync(path.join(ctx.fixture.root, 'launch-'));
    wrapper = path.join(launchDir, 'app-wrapper.sh');
    pidFile = path.join(launchDir, 'app.pid');
    fs.writeFileSync(wrapper, appWrapperScript(sh, ctx.application, pidFile), { mode: 0o700 });
    fs.writeFileSync(pidFile, '', { mode: 0o600 });
    const uid = process.getuid();
    const privates = [
      ['wrapper', wrapper, 0o700],
      ['pidfile', pidFile, 0o600],
    ];
    for (const [name, file, mode] of privates) {
      const stat = fs.statSync(file);
      if (!stat.isFile() || (stat.mode & 0o777) !== mode || stat.uid !== uid) {
        throw new Error(`session ${name}: must stay a ${mode.toString(8)} file of uid ${uid}`);
      }
    }
    const created = await request(
      base,
      'POST',
      '/session',
      {
        capabilities: {
          alwaysMatch: { browserName: 'wry', 'tauri:options': { application: wrapper } },
        },
      },
      B.session,
    );
    session = created.sessionId ?? created?.[W3C_ELEMENT];
    if (!session) throw new Error(`no sessionId: ${JSON.stringify(created)}`);
    // The wrapper exec'd the real binary, so its recorded $$ IS the Tauri app process: wait
    // for it now that the session (and thus the app) exists, then prove it is alive.
    pid = await waitFor(() => pidFrom(pidFile), B.element, 'positive app pid in the owned pidfile');
    appAlive();
    return {
      query: q,
      find,
      text,
      gone,
      enterUnlock,
      capture,
      appAlive,
      close,
      application: ctx.application, // the canonical real binary the wrapper execs
      wrapper, // the 0700 shim the W3C application capability points at
      pid, // the actual app process — never the driver's pid
      port,
    };
  } catch (cause) {
    if (session) await q('DELETE', '', undefined, 5_000).catch(() => {}); // the kill owns the rest
    await stopGroup(group); // accepted group cleanup even when session creation failed
    throw cause;
  }
}
