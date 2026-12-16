// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// WI-989 journey session mechanics — the launch + WebDriver plumbing the
// approval journey needs, in ONE shape the accepted harness already proved:
//
// * the driver group spawn is smoke-process.mjs's startDriverGroup contract
//   (detached process group, one log fd, `{child,pid,fd,error}` shape) with
//   only the inner command different: inside the SAME owned Xvfb display and
//   the SAME dbus-run-session private bus, `sh -c` first records the bus
//   address into an owned file, then execs tauri-driver. stopGroup() from
//   the accepted module therefore cleans this group up unchanged.
// * the app session re-uses the exported pieces of native-session.mjs
//   (appWrapperScript, parsePid, onPath) and keeps its exact guard invariants
//   (0700 dirs of this uid inside the owned base, exactly the four
//   APPRAFTER* vars, wrapper 0700 / pidfile 0600, the W3C capability points
//   at the wrapper, the recorded pid IS the app, bounded kill(pid,0) probes).
//   The plumbing is duplicated — not imported — because startNativeSession
//   builds its own group with a fixed inner command (no address capture); the
//   journey needs the recorder and the watcher on that one private bus.
// Importing this module does nothing.
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import net from 'node:net';
import path from 'node:path';
import { appWrapperScript, onPath, parsePid } from '../native-session.mjs';
import { stopGroup, waitFor } from '../smoke-process.mjs';

const B = { ready: 30_000, session: 30_000, element: 20_000, request: 10_000, pid: 20_000 };
const W3C_ELEMENT = 'element-6066-11e4-a52e-4f735466cecf';
export const UNLOCK_BUTTON = 'button[aria-label="Unlock"]';
export const LOCK_FIELD = 'form.lock-password-row input';
export const LOCK_SCREEN = 'main.lock-screen';
const ENTER = '\uE007';

/** Every JSONL line of an owned evidence file, best-effort ([] when absent). */
export function readJsonl(file) {
  try {
    return fs
      .readFileSync(file, 'utf8')
      .split('\n')
      .filter((line) => line.trim() !== '')
      .flatMap((line) => {
        try {
          return [JSON.parse(line)];
        } catch {
          return [];
        }
      });
  } catch {
    return [];
  }
}

/** The bus helper's stop: its stop file, a bounded exit wait, then TERM, then KILL. */
export async function stopBusRole(child, stopFile) {
  try {
    fs.writeFileSync(stopFile, 'stop\n', { mode: 0o600 });
  } catch {
    /* the stop file may already be gone with the bus dir */
  }
  const exited = await new Promise((resolve) => {
    const timer = setTimeout(() => resolve('timeout'), 3_000);
    child.once('exit', (code) => {
      clearTimeout(timer);
      resolve(`exit ${code}`);
    });
  });
  if (exited !== 'timeout') return exited;
  const term = await new Promise((resolve) => {
    const timer = setTimeout(() => resolve('timeout'), 2_000);
    child.once('exit', (code) => {
      clearTimeout(timer);
      resolve(`exit after TERM ${code}`);
    });
    child.kill('SIGTERM');
  });
  if (term !== 'timeout') return term;
  child.kill('SIGKILL');
  return 'SIGKILL';
}

/** The journey's environment: an explicit ALLOWLIST over the ambient process
    env plus the four fixture variables — never a blanket spread. Inherited
    ambient services and credentials (any inherited DBUS_SESSION_BUS_ADDRESS,
    SSH agents, token variables, …) are dropped wholesale: the only session
    bus address the driver's subtree ever sees is the one the group's own
    script exports after the private daemon is verified, and the only runtime
    dir is the journey-owned one. HOME/PATH stay (the sandbox user's own
    toolchain home and the devshell PATH the pinned tools and kubectl come
    from); XDG_RUNTIME_DIR is REPLACED, never inherited. */
const ENV_ALLOWLIST = ['PATH', 'HOME', 'LANG', 'LC_ALL', 'TZ', 'XDG_DATA_DIRS', 'LD_LIBRARY_PATH'];

export function fixtureEnv(fixture, password, runtimeDir) {
  const env = {};
  for (const name of ENV_ALLOWLIST) {
    if (process.env[name] !== undefined) env[name] = process.env[name];
  }
  if (runtimeDir !== undefined) {
    env.XDG_RUNTIME_DIR = runtimeDir;
    env.GDK_BACKEND = 'x11';
    // Do not fall back to the machine's system bus when it exists. This fixture has
    // only a session bus; the absent socket is in a freshly created, owned directory.
    env.DBUS_SYSTEM_BUS_ADDRESS = `unix:path=${path.join(runtimeDir, 'no-system-bus')}`;
  }
  env.APPRAFTER_CONFIG_DIR = fixture.store;
  env.APPRAFTER_DESKTOP_DATA_DIR = fixture.data;
  env.APPRAFTER_SANDBOX = fixture.store; // path-list semantics; the store is its own fence root
  env.APPRAFTER_DESKTOP_TEST_PASSWORD = password;
  return env;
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

const shQuote = (value) => `'${value.replaceAll("'", `'\\''`)}'`;

/**
 * The ONE driver group for the journey: xvfb-run -a (owned 1280x800 display)
 * → sh -c, which starts the journey's OWN dbus-daemon on the WI-980 owned
 * contract (a `unix:dir=` socket inside the owned bus dir, so the address is
 * short, connectable and never the host bus), records the printed address,
 * then execs... waits on tauri-driver, and stops the daemon behind it.
 * Everything the app later spawns (WebKitWebDriver's app child included)
 * inherits THAT bus and THAT display; the recorder and the watcher connect
 * to the recorded address from outside, and nothing ever touches a host
 * session bus.
 */
export async function startBusDriverGroup({ log, addressFile, busConf, env }) {
  if (env === undefined) throw new Error('startBusDriverGroup requires the fixture env');
  const sh = onPath('sh');
  if (sh === null) throw new Error('sh not found on the devshell PATH');
  const missing = ['xvfb-run', 'dbus-daemon', 'tauri-driver', 'WebKitWebDriver'].filter(
    (name) => !onPath(name),
  );
  if (missing.length > 0)
    throw new Error(`missing devshell tooling on PATH: ${missing.join(', ')}`);
  const port = await freePort();
  // FAIL CLOSED BEFORE THE DRIVER: the journey's own dbus-daemon must print
  // a connectable address, the address must name a real socket, and the
  // daemon must still be alive — only then does tauri-driver start. Any
  // failed step kills the daemon and exits nonzero; the driver (and with it
  // the whole app path) never starts against a broken or ambient bus.
  const script = `dbus-daemon --config-file=${shQuote(busConf)} --nofork --print-address=1 > ${shQuote(addressFile)} 2> ${shQuote(`${addressFile}.err`)} &
DBUSPID=$!
i=0
while [ $i -lt 100 ] && [ ! -s ${shQuote(addressFile)} ]; do sleep 0.1; i=$((i+1)); done
if [ ! -s ${shQuote(addressFile)} ]; then
  echo 'the private bus never printed an address' >&2
  kill "$DBUSPID" 2>/dev/null
  exit 3
fi
ADDR=$(cat ${shQuote(addressFile)})
SOCK=$(printf '%s' "$ADDR" | sed 's/^unix:path=//; s/,.*$//')
if [ ! -S "$SOCK" ]; then
  echo "the private bus socket is not a socket: $SOCK" >&2
  kill "$DBUSPID" 2>/dev/null
  exit 3
fi
if ! kill -0 "$DBUSPID" 2>/dev/null; then
  echo 'the private bus daemon died before the driver started' >&2
  exit 3
fi
export DBUS_SESSION_BUS_ADDRESS="$ADDR"
tauri-driver --port ${port} &
DRIVERPID=$!
wait "$DRIVERPID"
RC=$?
kill "$DBUSPID" 2>/dev/null
wait "$DBUSPID" 2>/dev/null
exit $RC
`;
  const fd = fs.openSync(log, 'a');
  const argv = ['xvfb-run', '-a', '-s', '-screen 0 1280x800x24', '--', sh, '-c', script];
  let child;
  try {
    child = spawn(argv[0], argv.slice(1), { detached: true, stdio: ['ignore', fd, fd], env });
  } catch (cause) {
    fs.closeSync(fd);
    throw new Error(`driver spawn failed: ${cause.message}`);
  }
  const group = { child, pid: child.pid, fd, error: null, port, base: `http://127.0.0.1:${port}` };
  child.on('error', (cause) => {
    group.error = cause;
  });
  return group;
}

/** The owned bus config (WI-980's PrivateBus contract): a `unix:dir=` listen
    socket inside the owned bus dir, EXTERNAL auth, everything allowed on the
    private bus, no activation entries. */
export function writeBusConf(busDir, busConf) {
  const text = `<busconfig>
  <type>session</type>
  <listen>unix:dir=${busDir}</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
`;
  fs.writeFileSync(busConf, text, { mode: 0o600 });
}

/** The strict owned-address check (the WI-980 launcher's shape): one
    `unix:path=<socket>,guid=<32 hex>` line, the socket a real socket file.
    Anything else returns the reason, never an address. */
export function ownedAddressOf(text, busDir) {
  const line = String(text ?? '')
    .split('\n')
    .map((line) => line.trim())
    .find((line) => line.startsWith('unix:'));
  if (line === undefined) return { error: 'no unix: address line in the address file' };
  if (line.includes(';'))
    return { error: `multiple addresses are not the owned contract: ${line}` };
  const rest = line.startsWith('unix:path=') ? line.slice('unix:path='.length) : null;
  if (rest === null) return { error: `the owned address must be a unix:path: ${line}` };
  const [socket, keys] = rest.split(',');
  const guid = keys?.startsWith('guid=') ? keys.slice('guid='.length) : null;
  if (guid === null || guid.length !== 32 || !/^[0-9a-f]+$/.test(guid)) {
    return { error: `the owned address's only extra key must be 32-hex guid=: ${line}` };
  }
  if (!path.isAbsolute(socket)) return { error: `the owned socket is not absolute: ${socket}` };
  let stat;
  try {
    stat = fs.statSync(socket);
  } catch (cause) {
    return { error: `the owned socket is not there: ${cause.message}` };
  }
  if (!stat.isSocket()) return { error: `the owned socket is not a socket: ${socket}` };
  const resolved = path.resolve(socket);
  const inside = path.resolve(busDir);
  if (resolved !== inside && !resolved.startsWith(`${inside}${path.sep}`)) {
    return { error: `the owned socket ${socket} is not under the owned bus dir` };
  }
  return { address: line, socket: resolved };
}

const pidFrom = (file) => {
  try {
    return parsePid(fs.readFileSync(file, 'utf8'));
  } catch {
    return false;
  }
};

/**
 * One guarded app session over an ALREADY-RUNNING driver group: the same
 * gate native-session.mjs runs before its single launch (0700 root/store/data
 * of this uid inside the owned base, canonical regular binary, exactly the
 * four fixture vars), the same per-session wrapper + pidfile shape, the same
 * W3C application capability, the same strict pid evidence. Returns focused
 * DOM ops plus pid fields; close() is the caller's one cleanup path after a
 * failure here (the group stop owns the rest).
 */
export async function startAppSession({ application, fixture, password, group }) {
  if (!fixture?.root || !fixture?.store || !fixture?.data) {
    throw new Error('startAppSession requires fixture: { root, store, data }');
  }
  if (typeof application !== 'string' || typeof password !== 'string') {
    throw new Error('startAppSession requires string application and password');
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
  // session.mjs lives in approval-bus/: the owned fixture base is the native
  // harness's own .artifacts (one level up).
  const base = fs.realpathSync(path.join(import.meta.dirname, '..', '.artifacts'));
  const uid = process.getuid();
  const inside = (dir, parent) => dir === parent || dir.startsWith(`${parent}${path.sep}`);
  // The same gate, before any child spawns.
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
    APPRAFTER_SANDBOX: ctx.fixture.store,
    APPRAFTER_DESKTOP_TEST_PASSWORD: password,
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
  const q = (method, tail, body, timeoutMs) =>
    request(group.base, method, `/session/${ctx.session}${tail}`, body, timeoutMs);
  const search = (selector) => q('POST', '/element', { using: 'css selector', value: selector });
  const find = (selector, timeoutMs = B.element) =>
    waitFor(() => search(selector).then(elementId), timeoutMs, selector);
  // XPath find for DOM whose accessible name is its text (the lock screen's
  // plain Unlock button carries no aria-label on this base).
  const findUsing = (using, value, timeoutMs = B.element) =>
    waitFor(
      () => q('POST', '/element', { using, value }).then(elementId),
      timeoutMs,
      `${using}: ${value}`,
    );
  const text = (id) => q('GET', `/element/${id}/text`).then((t) => t.trim());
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
  const typeText = async (field, value) => {
    await q('POST', `/element/${field}/value`, { text: value });
  };
  // Unlock: the Unlock button's enabled state first (still-disabled retries),
  // then the form's own Enter path — no click is claimed, only this Enter.
  const enterUnlock = async (field) => {
    const unlock = await find(UNLOCK_BUTTON);
    const enabled = () => q('GET', `/element/${unlock}/property/disabled`).then((v) => v === false);
    await waitFor(enabled, B.element, 'Unlock button enabled');
    await q('POST', `/element/${field}/value`, { text: ENTER });
  };
  const captureTo = (file) =>
    q('GET', '/screenshot', undefined, 30_000).then((b64) =>
      fs.writeFileSync(file, Buffer.from(b64, 'base64')),
    );
  const probe = () => {
    try {
      process.kill(ctx.pid, 0);
      return true;
    } catch (cause) {
      if (cause.code === 'ESRCH') return false;
      throw cause;
    }
  };
  const appAlive = () => {
    if (!probe()) throw new Error(`app pid ${ctx.pid} is not alive during its session`);
    return true;
  };
  // The wrapper exec's the real binary, so its recorded $$ IS the app.
  const launchDir = fs.mkdtempSync(path.join(ctx.fixture.root, 'launch-'));
  fs.chmodSync(launchDir, 0o700);
  const wrapper = path.join(launchDir, 'app-wrapper.sh');
  const pidFile = path.join(launchDir, 'app.pid');
  const sh = onPath('sh');
  if (sh === null) throw new Error('sh not found on the devshell PATH');
  fs.writeFileSync(wrapper, appWrapperScript(sh, ctx.application, pidFile), { mode: 0o700 });
  fs.writeFileSync(pidFile, '', { mode: 0o600 });
  for (const [name, file, mode] of [
    ['wrapper', wrapper, 0o700],
    ['pidfile', pidFile, 0o600],
  ]) {
    const stat = fs.statSync(file);
    if (!stat.isFile() || (stat.mode & 0o777) !== mode || stat.uid !== uid) {
      throw new Error(`session ${name}: must stay a ${mode.toString(8)} file of uid ${uid}`);
    }
  }
  const created = await request(
    group.base,
    'POST',
    '/session',
    {
      capabilities: {
        alwaysMatch: { browserName: 'wry', 'tauri:options': { application: wrapper } },
      },
    },
    B.session,
  );
  ctx.session = created.sessionId ?? created?.[W3C_ELEMENT];
  if (!ctx.session) throw new Error(`no sessionId: ${JSON.stringify(created)}`);
  ctx.pid = await waitFor(() => pidFrom(pidFile), B.pid, 'positive app pid in the owned pidfile');
  appAlive();
  return {
    query: q,
    find,
    findUsing,
    text,
    gone,
    typeText,
    enterUnlock,
    captureTo,
    appAlive,
    wrapper, // the 0700 shim the W3C application capability points at
    application: ctx.application, // the canonical real binary the wrapper execs
    pid: ctx.pid, // the actual app process — never the driver's pid
    pidFile,
    close: async () => {
      if (ctx.session) await q('DELETE', '', undefined, 5_000).catch(() => {}); // the kill owns the rest
      return { sessionDeleted: true };
    },
  };
}

/** Wait for the driver's /status ready=true (throws on a recorded spawn error). */
export function awaitDriverReady(group, timeoutMs = B.ready) {
  const ready = () => {
    if (group.error !== null) {
      const error = new Error(`driver spawn failed: ${group.error.message}`);
      error.fatal = true;
      throw error;
    }
    return request(group.base, 'GET', '/status', undefined, 2_000).then((status) => {
      if (status?.ready !== true) {
        throw new Error(`driver not ready: ${status?.message ?? JSON.stringify(status)}`);
      }
      return status;
    });
  };
  return waitFor(ready, timeoutMs, 'tauri-driver /status ready=true');
}

export { stopGroup, waitFor };
