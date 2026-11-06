// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// WI-837 native WebView smoke — harness only. One always-private-DBus attempt: launches the
// real test-build binary under an owned Xvfb display through dbus-run-session → tauri-driver →
// WebKitWebDriver, submits the lock screen's own password form with the Enter key (the
// synthesized WebDriver click does not submit here), and asserts the empty Targets view
// mounts. WebDriver DOM commands only — no executeScript, no native invoke, no privileged
// seam. Proves native launch + fake-auth unlock + empty mount ONLY; NOT Core
// Inbox/read-state/restart (WI-433's gates cover those).
// Usage (from desktop/, in the nix devshell): bun e2e/native/smoke.mjs --application <abs path>
// Exits 0 passed · 1 assertion/scenario failure · 2 usage · 3 startup failure. Every launch is
// gated by launch(): owned 0700 fixture inside .artifacts, exactly the four APPRAFTER* env
// vars, canonical binary — before any child spawns (see smoke-process.mjs for group cleanup).

import fs from 'node:fs';
import net from 'node:net';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { startDriverGroup, stopGroup, waitFor } from './smoke-process.mjs';

const HERE = path.dirname(fileURLToPath(import.meta.url));
const BASE = path.join(HERE, '.artifacts'); // the only owned fixture base; no launches outside
const PASSWORD = 'apprafter-native-smoke-password'; // fixed synthetic fixture password
const LOCK_FIELD = 'form.lock-password-row input';
const UNLOCK_BUTTON = 'button[aria-label="Unlock"]';
const LOCK_SCREEN = 'main.lock-screen';
const LOCK_TITLE = 'h1.lock-title';
const TARGETS_TITLE = 'h1.page-title'; // TargetsPage's PageHeader title
const EMPTY_TITLE = 'h2.state-title'; // the empty store's StatePanel title
const LOCK_TITLE_TEXT = 'AppRafter is locked';
const TARGETS_TITLE_TEXT = 'Open a cluster';
const EMPTY_TITLE_TEXT = 'No targets yet';
const B = { ready: 30_000, session: 30_000, element: 20_000, request: 10_000 };
const W3C_ELEMENT = 'element-6066-11e4-a52e-4f735466cecf';

function parseArgs(argv) {
  let application = null;
  for (let i = 0; i < argv.length; i += 1) {
    if (argv[i] === '--application') [application, i] = [argv[i + 1] ?? null, i + 1];
    else if (argv[i].startsWith('--application=')) application = argv[i].slice(15);
    else return console.error(`unknown argument: ${argv[i]}`) || null;
  }
  if (!application || !path.isAbsolute(application)) {
    console.error('usage: bun e2e/native/smoke.mjs --application <absolute built binary>');
    return null;
  }
  try {
    if (!fs.statSync(application).isFile()) throw new Error('not a regular file');
    fs.accessSync(application, fs.constants.X_OK);
  } catch (cause) {
    console.error(`--application is not an executable file: ${application} (${cause.message})`);
    return null;
  }
  return application;
}

function makeFixture() {
  fs.mkdirSync(BASE, { recursive: true });
  const root = fs.mkdtempSync(path.join(BASE, 'smoke-'));
  const store = path.join(root, 'store');
  const data = path.join(root, 'data');
  for (const dir of [root, store, data]) {
    fs.mkdirSync(dir, { recursive: true });
    fs.chmodSync(dir, 0o700);
  }
  return { root, store, data };
}

/** Only the four fixture variables are added; HOME/PATH are never overridden. */
function fixtureEnv(fixture) {
  return {
    ...process.env,
    APPRAFTER_CONFIG_DIR: fixture.store,
    APPRAFTER_DESKTOP_DATA_DIR: fixture.data,
    APPRAFTER_SANDBOX: fixture.store, // path-list semantics; the store is its own fence root
    APPRAFTER_DESKTOP_TEST_PASSWORD: PASSWORD,
  };
}

function onPath(name) {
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

/**
 * The ONE app-launch gate, before the single always-private-DBus launch: root/store/data must
 * be canonical 0700 directories owned by this process uid, root canonically inside the owned
 * .artifacts base and store/data canonically inside root (realpath rejects symlink escapes),
 * the binary must canonicalize to an executable file, and the env must add exactly the four
 * fixture variables at those canonical paths. Anything else is refused before a child spawns.
 */
function launch(port, ctx) {
  const root = fs.realpathSync(ctx.fixture.root);
  const base = fs.realpathSync(BASE);
  const uid = process.getuid();
  const inside = (dir, parent) => dir === parent || dir.startsWith(`${parent}${path.sep}`);
  for (const [name, dir, parent] of [
    ['root', root, base],
    ['store', fs.realpathSync(ctx.fixture.store), root],
    ['data', fs.realpathSync(ctx.fixture.data), root],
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
  ctx.fixture.root = root;
  ctx.fixture.store = fs.realpathSync(ctx.fixture.store);
  ctx.fixture.data = fs.realpathSync(ctx.fixture.data);
  ctx.application = fs.realpathSync(ctx.application);
  if (!fs.statSync(ctx.application).isFile()) {
    throw new Error('--application does not canonicalize to a regular file');
  }
  const expect = {
    APPRAFTER_CONFIG_DIR: ctx.fixture.store,
    APPRAFTER_DESKTOP_DATA_DIR: ctx.fixture.data,
    APPRAFTER_SANDBOX: ctx.fixture.store, // path-list semantics; the store is its own fence root
    APPRAFTER_DESKTOP_TEST_PASSWORD: PASSWORD,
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

/** The one bounded startup + scenario attempt; launch() owns the app spawn, stopGroup the end. */
async function attempt(port, ctx) {
  const base = `http://127.0.0.1:${port}`;
  const group = launch(port, ctx);
  const { application, fixture, assertions } = ctx;
  let session = null;
  const q = (method, tail, body, timeoutMs) =>
    request(base, method, `/session/${session}${tail}`, body, timeoutMs);
  const say = (name, ok, actual) => {
    const detail = actual === undefined ? null : JSON.stringify(actual);
    assertions.push({ name, ok, detail });
    console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${detail ? ` — ${detail}` : ''}`);
  };
  const search = (selector) => q('POST', '/element', { using: 'css selector', value: selector });
  const find = (selector, timeoutMs = B.element) =>
    waitFor(() => search(selector).then(elementId), timeoutMs, selector);
  const textOf = (id) => q('GET', `/element/${id}/text`).then((t) => t.trim());
  // Readiness predicate: strict — it THROWS unless status.ready === true (spawn failures are
  // fatal); waitFor retries the throw until the driver is ready or the bound expires.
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
  // "Gone" predicate: resolves true only when the selector no longer resolves; a fulfilled
  // false is retried by waitFor and can never pass as success.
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
  try {
    await waitFor(ready, B.ready, 'tauri-driver /status ready=true');
    const caps = {
      capabilities: { alwaysMatch: { browserName: 'wry', 'tauri:options': { application } } },
    };
    const created = await request(base, 'POST', '/session', caps, B.session);
    session = created.sessionId ?? created?.[W3C_ELEMENT];
    if (!session) throw new Error(`no sessionId: ${JSON.stringify(created)}`);
    const field = await find(LOCK_FIELD);
    say('lock screen shows the password field', true, await textOf(field));
    const lockTitle = await textOf(await find(LOCK_TITLE));
    const lockOk = lockTitle === LOCK_TITLE_TEXT;
    say(`lock title is ${LOCK_TITLE_TEXT}`, lockOk, lockTitle);
    if (!lockOk) throw new Error('unexpected lock screen');
    await q('POST', `/element/${field}/value`, { text: PASSWORD });
    const unlock = await find(UNLOCK_BUTTON);
    // "Enabled" predicate: false (still disabled) is retried by waitFor; true passes.
    const enabled = () => q('GET', `/element/${unlock}/property/disabled`).then((v) => v === false);
    await waitFor(enabled, B.element, 'Unlock button enabled');
    // Genuine submission through the form's own Enter path (the synthesized WebDriver click
    // does not submit in this environment); no click is claimed, only this Enter is sent.
    await q('POST', `/element/${field}/value`, { text: '\uE007' });
    await gone(LOCK_SCREEN);
    ctx.submitPath = 'enter';
    say('lock screen is gone after unlock (submitPath=enter)', true, 'enter');
    const targets = await textOf(await find(TARGETS_TITLE));
    const targetsOk = targets === TARGETS_TITLE_TEXT;
    say(`Targets title is ${TARGETS_TITLE_TEXT}`, targetsOk, targets);
    const empty = await textOf(await find(EMPTY_TITLE));
    const emptyOk = empty === EMPTY_TITLE_TEXT;
    say(`empty store shows ${EMPTY_TITLE_TEXT}`, emptyOk, empty);
    const shot = path.join(fixture.root, 'screenshot.png');
    fs.writeFileSync(shot, Buffer.from(await q('GET', '/screenshot'), 'base64'));
    return assertions.every((a) => a.ok);
  } finally {
    if (session) {
      await q('DELETE', '', undefined, 5_000).catch(() => {}); // the kill owns the rest
    }
    await stopGroup(group);
  }
}

async function main() {
  const application = parseArgs(process.argv.slice(2));
  if (application === null) process.exit(2);
  const missing = ['xvfb-run', 'dbus-run-session', 'tauri-driver', 'WebKitWebDriver'].filter(
    (name) => !onPath(name),
  );
  if (missing.length > 0)
    process.exit(console.error(`missing devshell tooling on PATH: ${missing.join(', ')}`) || 3);
  const fixture = makeFixture();
  const ctx = { application, fixture, env: fixtureEnv(fixture), assertions: [], submitPath: null };
  const results = {
    scope: 'launch/unlock/empty mount; NOT Core Inbox/read-state/restart acceptance',
    application,
    fixtureRoot: fixture.root,
    submitPath: null,
    attempts: [],
    assertions: ctx.assertions,
    exit: null,
  };
  const resultPath = path.join(fixture.root, 'results.json');
  let exitCode = 1;
  try {
    const port = await freePort();
    const entry = { mode: 'xvfb+private-dbus', port, error: null };
    results.attempts.push(entry);
    const ok = await attempt(port, ctx);
    results.submitPath = ctx.submitPath;
    entry.result = ok ? 'passed' : 'assertions-failed';
    exitCode = ok ? 0 : 1;
  } catch (cause) {
    const entry = results.attempts.at(-1);
    if (entry) entry.error = cause.message;
    console.error(cause.stack ?? String(cause));
    exitCode = results.assertions.some((a) => !a.ok) ? 1 : 3;
  } finally {
    results.exit = exitCode;
    fs.writeFileSync(resultPath, `${JSON.stringify(results, null, 2)}\n`);
    const passed = ctx.assertions.filter((x) => x.ok).length;
    const verdict = exitCode === 0 ? 'PASSED' : 'FAILED';
    console.log(`smoke ${verdict}: ${passed}/${ctx.assertions.length}, exit ${exitCode}`);
    console.log(`evidence: ${fixture.root}`);
  }
  process.exit(exitCode);
}

await main();
