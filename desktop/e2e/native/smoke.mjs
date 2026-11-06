// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// WI-837 native WebView smoke, since WI-843 a thin scenario consumer: the guarded private-DBus
// launch, owned wrapper + app-pid lifecycle and WebDriver mechanics live in native-session.mjs.
// Keeps its own fresh 0700 empty store/data, the same five actual DOM assertions, the
// screenshot and results.json, and records truthful app-pid evidence (alive during the
// session, gone after cleanup). Proves launch + fake-auth unlock + empty mount ONLY; NOT Core
// Inbox/read-state/restart (WI-433's gates cover those).
// Usage (from desktop/, in the nix devshell): bun e2e/native/smoke.mjs --application <abs path>
// Exits 0 passed · 1 assertion/scenario failure · 2 usage · 3 startup/cleanup failure.
import fs from 'node:fs';
import path from 'node:path';
import { onPath, startNativeSession } from './native-session.mjs';

const BASE = path.join(import.meta.dir, '.artifacts'); // the only owned fixture base
const PASSWORD = 'apprafter-native-smoke-password'; // fixed synthetic fixture password
const LOCK_FIELD = 'form.lock-password-row input';
const LOCK_SCREEN = 'main.lock-screen';
const LOCK_TITLE = 'h1.lock-title';
const TARGETS_TITLE = 'h1.page-title'; // TargetsPage's PageHeader title
const EMPTY_TITLE = 'h2.state-title'; // the empty store's StatePanel title
const LOCK_TITLE_TEXT = 'AppRafter is locked';
const TARGETS_TITLE_TEXT = 'Open a cluster';
const EMPTY_TITLE_TEXT = 'No targets yet';
const TOOLS = ['xvfb-run', 'dbus-run-session', 'tauri-driver', 'WebKitWebDriver'];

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

/** The one scenario: unlock via the form's Enter path, assert the empty Targets mount. */
async function scenario(session, say, results) {
  const { query, find, text, gone, enterUnlock, capture, appAlive } = session;
  results.appPidAliveBefore = appAlive(); // bounded kill(pid, 0) — this owned pid only
  console.log(`app pid ${session.pid} alive before assertions (wrapper ${session.wrapper})`);
  const field = await find(LOCK_FIELD);
  say('lock screen shows the password field', true, await text(field));
  const lockTitle = await text(await find(LOCK_TITLE));
  say(`lock title is ${LOCK_TITLE_TEXT}`, lockTitle === LOCK_TITLE_TEXT, lockTitle);
  if (lockTitle !== LOCK_TITLE_TEXT) throw new Error('unexpected lock screen');
  await query('POST', `/element/${field}/value`, { text: PASSWORD });
  await enterUnlock(field);
  await gone(LOCK_SCREEN);
  results.submitPath = 'enter';
  say('lock screen is gone after unlock (submitPath=enter)', true, 'enter');
  const targets = await text(await find(TARGETS_TITLE));
  say(`Targets title is ${TARGETS_TITLE_TEXT}`, targets === TARGETS_TITLE_TEXT, targets);
  const empty = await text(await find(EMPTY_TITLE));
  say(`empty store shows ${EMPTY_TITLE_TEXT}`, empty === EMPTY_TITLE_TEXT, empty);
  await capture(); // the fixture-root screenshot evidence
}

async function main() {
  const application = parseArgs(process.argv.slice(2));
  if (application === null) process.exit(2);
  const missing = TOOLS.filter((name) => !onPath(name));
  if (missing.length > 0)
    process.exit(console.error(`missing devshell tooling on PATH: ${missing.join(', ')}`) || 3);
  const fixture = makeFixture();
  const assertions = [];
  const results = {
    scope: 'launch/unlock/empty mount; NOT Core Inbox/read-state/restart acceptance',
    application,
    fixtureRoot: fixture.root,
    submitPath: null,
    attempts: [],
    assertions,
    exit: null,
  };
  const resultPath = path.join(fixture.root, 'results.json');
  const say = (name, ok, actual) => {
    const detail = actual === undefined ? null : JSON.stringify(actual);
    assertions.push({ name, ok, detail });
    console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${detail ? ` — ${detail}` : ''}`);
  };
  let exitCode = 1;
  try {
    const session = await startNativeSession({ application, fixture, password: PASSWORD });
    const entry = { mode: 'xvfb+private-dbus+owned-wrapper', port: session.port, error: null };
    results.attempts.push(entry);
    results.appBinary = session.application;
    results.appWrapper = session.wrapper;
    results.appPid = session.pid;
    try {
      await scenario(session, say, results);
      const ok = assertions.every((a) => a.ok);
      entry.result = ok ? 'passed' : 'assertions-failed';
      exitCode = ok ? 0 : 1;
    } finally {
      const { pidGone } = await session.close(); // DELETE → group cleanup → bounded pid-gone
      results.appPidAbsentAfterClose = pidGone;
      console.log(`app pid ${session.pid} gone after cleanup: ${pidGone}`);
    }
  } catch (cause) {
    const entry = results.attempts.at(-1);
    if (entry) entry.error = cause.message;
    console.error(cause.stack ?? String(cause));
    exitCode = assertions.some((a) => !a.ok) ? 1 : 3;
  } finally {
    results.exit = exitCode;
    fs.writeFileSync(resultPath, `${JSON.stringify(results, null, 2)}\n`);
    const passed = assertions.filter((x) => x.ok).length;
    const verdict = exitCode === 0 ? 'PASSED' : 'FAILED';
    console.log(`smoke ${verdict}: ${passed}/${assertions.length}, exit ${exitCode}`);
    console.log(`evidence: ${fixture.root}`);
  }
  process.exit(exitCode);
}

await main();
