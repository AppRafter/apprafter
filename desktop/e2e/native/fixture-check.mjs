// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Standalone integration check for the owned loopback fixture (WI-840):
//! `cd desktop && bun e2e/native/fixture-check.mjs` builds a fixture from the
//! factory (./fixture.mjs), then drives the REAL pinned kubectl — explicit
//! owned --kubeconfig, --cache-dir and --request-timeout=5s — through the
//! four NOTE1557B status argv, asserting the owned-seed/privacy properties,
//! the served JSON, the discovery proof and no unexpected route.
//!
//! The kubectl children are ASYNC owned spawns on purpose: the fake API
//! serves on this same event loop, so spawnSync would block answering and
//! deadlock the client. Bounds: SIGTERM at KILL_MS, SIGKILL after a short
//! grace; every stream is captured (capped) and the child is always waited
//! for, so nothing is left behind. Actual exits, counts and every failed
//! check are printed as JSON; the exit code is 0 only on a full pass.
//!
//! History from the first real runs (kept as the check's own record): 14
//! routes on /apis/<group>/<version> answered 404 until the served-group
//! prefix bug was fixed; intermediate seed directories stayed at umask mode
//! until the seed began making and chmodding every level; kubectl 1.36
//! flattens list reads into client-side `v1 List` envelopes whose ITEMS keep
//! the served apiVersion/kind, so the assertions target the items — which is
//! also what the native reader parses (cli-core reads `.items[]` only).
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import { join } from 'node:path';
import { createFixture, FIXTURE_TIME, PROOF, privateDir, TARGET, VERSION } from './fixture.mjs';

const REQUEST_TIMEOUT = '5s';
const KILL_MS = 15000; // our own hang bound: request timeout + start/parse grace
const TERM_GRACE_MS = 2000; // SIGTERM -> SIGKILL grace for a hung owned child
const STREAM_CAP = 1 << 20; // per-stream capture cap; fixture answers are tiny

// The four NOTE1557B status reads; client flags stay in front of every argv.
const STATUS_COMMANDS = [
  ['platformstack', ['get', 'platformstack', 'default', '-n', 'apprafter-system', '-o', 'json']],
  ['apprafterApplications', ['get', 'application.apprafter.io', '-l', '', '-A', '-o', 'json']],
  ['argoApplications', ['get', 'application.argoproj.io', '-l', '', '-n', 'argocd', '-o', 'json']],
  ['migrationplans', ['get', 'migrationplan', '-A', '-o', 'json']],
].map(([name, args]) => ({ name, args }));

// One kubectl read as an OWNED child: async so the fixture server keeps
// answering on the shared event loop (see the module doc).
async function runKubectl(args) {
  const child = spawn('kubectl', args, { stdio: ['ignore', 'pipe', 'pipe'] });
  const stdout = [];
  const stderr = [];
  let captured = 0;
  const gather = (chunks) => (chunk) => {
    if (captured < STREAM_CAP) {
      captured += chunk.length;
      chunks.push(chunk);
    }
  };
  child.stdout.on('data', gather(stdout));
  child.stderr.on('data', gather(stderr));
  let bound = null; // which of OUR bounds fired, if any
  const termTimer = setTimeout(() => {
    bound = 'SIGTERM';
    child.kill('SIGTERM');
  }, KILL_MS);
  const killTimer = setTimeout(() => {
    bound = 'SIGKILL';
    child.kill('SIGKILL');
  }, KILL_MS + TERM_GRACE_MS);
  const outcome = await new Promise((resolve) => {
    child.once('error', (error) => resolve({ error })); // spawn failure
    child.once('close', (status, signal) => resolve({ status, signal }));
  });
  clearTimeout(termTimer);
  clearTimeout(killTimer);
  return {
    error: outcome.error ?? null,
    status: outcome.error ? null : outcome.status,
    signal: outcome.signal ?? null, // the signal that actually ended the child
    ownBound: bound,
    stdout: Buffer.concat(stdout).toString('utf8'),
    stderr: Buffer.concat(stderr).toString('utf8'),
  };
}

const check = (checks, name, ok, detail) =>
  checks.push(ok ? { name, ok } : { name, ok, detail: String(detail) });
const rfc3339 = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d+)?(Z|[+-]\d{2}:\d{2})$/;
const readyOf = (body) => body?.status?.conditions?.find((entry) => entry.type === 'Ready');

function walkTree(root, into = { dirs: [], files: [] }) {
  for (const entry of fs.readdirSync(root, { withFileTypes: true })) {
    const path = join(root, entry.name);
    if (entry.isDirectory()) {
      into.dirs.push(path);
      walkTree(path, into);
    } else {
      into.files.push(path);
    }
  }
  return into;
}

// The owned-seed and privacy contract, asserted straight from the created
// fixture: modes, seed contents, state shape, kubeconfig credential-freedom,
// the empty data root.
function checkSeed(checks, fixture) {
  const { dirs, files } = walkTree(fixture.root);
  const modeOf = (path) => fs.statSync(path).mode & 0o777;
  const offenders = (paths, want) => paths.filter((path) => modeOf(path) !== want).join(',');
  const textOf = (path) => fs.readFileSync(path, 'utf8');
  const noCredentials = files.filter((path) => path.endsWith('credentials.yaml'));
  const state = JSON.parse(
    textOf(join(fixture.storeRoot, 'state', TARGET, '.apprafter', 'state.json')),
  );
  const cloud = state?.hetzner_cloud;
  const kubeconfig = textOf(fixture.kubeconfigPath);
  const credentials = [
    'exec:',
    'token:',
    'client-certificate',
    'client-key',
    'username:',
    'password:',
  ];
  const secretsFree = (text) => credentials.every((needle) => !text.includes(needle));
  check(
    checks,
    'every directory is 0700',
    dirs.every((path) => modeOf(path) === 0o700),
    offenders(dirs, 0o700),
  );
  check(
    checks,
    'every file is 0600',
    files.every((path) => modeOf(path) === 0o600),
    offenders(files, 0o600),
  );
  check(
    checks,
    'no credentials.yaml in the fixture',
    noCredentials.length === 0,
    noCredentials.join(','),
  );
  check(
    checks,
    'store config.yaml: version 1, native-fixture active',
    textOf(join(fixture.storeRoot, 'config.yaml')) === `version: 1\nactive_target: ${TARGET}\n`,
    textOf(join(fixture.storeRoot, 'config.yaml')),
  );
  check(
    checks,
    'target config.yaml: provider hetzner-cloud',
    textOf(join(fixture.storeRoot, 'targets', TARGET, 'config.yaml')) ===
      'provider: hetzner-cloud\n',
    textOf(join(fixture.storeRoot, 'targets', TARGET, 'config.yaml')),
  );
  check(
    checks,
    'state hetzner_cloud: server_id 7 / fixture-node',
    cloud?.server_id === 7 && cloud?.server_name === 'fixture-node',
    JSON.stringify(cloud)?.slice(0, 200),
  );
  check(
    checks,
    'state kubeconfig_yaml is the fixture kubeconfig',
    cloud?.kubeconfig_yaml === kubeconfig,
    'drift between state and kubeconfig file',
  );
  check(
    checks,
    'state has no age-sealed fields',
    Object.keys(cloud ?? {}).every((key) => !key.endsWith('_age')),
    Object.keys(cloud ?? {}).join(','),
  );
  check(
    checks,
    'kubeconfig: owned loopback only, no exec auth or credentials',
    kubeconfig.includes(`server: ${fixture.baseURL}`) && secretsFree(kubeconfig),
    kubeconfig.slice(0, 200),
  );
  check(
    checks,
    'dataRoot stays empty (no Inbox/event/prefs preseed)',
    fs.readdirSync(fixture.dataRoot).length === 0,
    fs.readdirSync(fixture.dataRoot).join(','),
  );
}

async function selfCheck() {
  const checks = [];
  const exits = {};
  const fixture = await createFixture();
  const { routes } = fixture;
  const cache = join(fixture.root, 'cache');
  privateDir(cache);
  checkSeed(checks, fixture);
  const flags = ['--kubeconfig', fixture.kubeconfigPath, `--request-timeout=${REQUEST_TIMEOUT}`];
  flags.push('--cache-dir', cache);
  const eq = (value, expected, name) =>
    check(checks, name, value === expected, `${value} (want ${expected})`);
  try {
    const outputs = {};
    for (const command of STATUS_COMMANDS) {
      const run = await runKubectl([...flags, ...command.args]);
      exits[command.name] = run.status;
      if (run.error) {
        check(
          checks,
          `run ${command.name}`,
          false,
          `${run.error} — install kubectl (nix develop .#desktop pins it)`,
        );
        continue;
      }
      if (run.ownBound ?? run.signal) {
        check(
          checks,
          `bounded ${command.name}`,
          false,
          `kubectl died on ${run.ownBound ?? run.signal}`,
        );
        continue;
      }
      check(checks, `exit ${command.name}`, run.status === 0, `exit ${run.status}: ${run.stderr}`);
      try {
        outputs[command.name] = JSON.parse(run.stdout);
      } catch {
        check(
          checks,
          `json ${command.name}`,
          false,
          `stdout was not JSON: ${run.stdout.slice(0, 200)}`,
        );
      }
    }
    const stack = outputs.platformstack;
    const apps = outputs.apprafterApplications;
    const argo = outputs.argoApplications;
    const plans = outputs.migrationplans;
    const held = apps?.items?.[0];
    const ready = readyOf(held);
    const stamp = ready?.lastTransitionTime;
    eq(stack?.kind, 'PlatformStack', 'platformstack kind');
    eq(stack?.apiVersion, `apprafter.io/${VERSION}`, 'platformstack apiVersion');
    eq(stack?.metadata?.name, 'default', 'platformstack name');
    eq(stack?.metadata?.namespace, 'apprafter-system', 'platformstack namespace');
    eq(readyOf(stack)?.status, 'True', 'platformstack Ready=True');
    eq(stack?.spec?.backup, undefined, 'platformstack backups disabled (no spec.backup)');
    // kubectl 1.3x flattens every list read into a client-side `v1 List`
    // envelope; the items keep the served apiVersion/kind, which is what the
    // native reader parses (cli-core reads `.items[]` only).
    eq(apps?.apiVersion, 'v1', 'application list envelope is kubectl-flattened v1');
    eq(held?.kind, 'Application', 'held application kind (source-backed)');
    eq(held?.apiVersion, `apprafter.io/${VERSION}`, 'held application apiVersion (source-backed)');
    eq(apps?.items?.length, 1, 'exactly one held application');
    eq(held?.metadata?.namespace, 'shop', 'held application namespace');
    eq(held?.metadata?.name, 'shop-1', 'held application name');
    eq(ready?.status, 'False', 'held Ready=False');
    eq(ready?.reason, 'AwaitingResourceClaim', 'held Ready reason');
    eq(ready?.message, 'Fixture dependency is not ready', 'held Ready message');
    eq(stamp, FIXTURE_TIME, 'held stable lastTransitionTime');
    check(checks, 'held stamp is RFC3339', rfc3339.test(stamp ?? ''), stamp);
    eq(argo?.kind, 'List', 'argo list envelope');
    eq(argo?.apiVersion, 'v1', 'argo list envelope apiVersion');
    eq(argo?.items?.length, 0, 'argo registrations empty');
    eq(plans?.kind, 'List', 'migration plan list envelope');
    eq(plans?.apiVersion, 'v1', 'migration plan list envelope apiVersion');
    eq(plans?.items?.length, 0, 'migration plans empty');
    // Discovery proof: kubectl resolved both groups through the legacy
    // discovery endpoints before any resource read.
    const served = routes.filter((route) => route.status === 200).map((route) => route.path);
    for (const path of PROOF) {
      check(checks, `discovery ${path}`, served.includes(path), 'was never requested');
    }
    const unexpected = routes.filter((route) => route.status !== 200);
    check(checks, 'no unexpected route', unexpected.length === 0, JSON.stringify(unexpected));
    const ok = checks.every((entry) => entry.ok);
    const counts = {
      requests: routes.length,
      unexpected: unexpected.length,
      checks: checks.length,
    };
    const failures = checks.filter((entry) => !entry.ok);
    console.log(JSON.stringify({ ok, exits, counts, failures, checks }, null, 2));
    process.exitCode = ok ? 0 : 1;
  } finally {
    await fixture.close();
  }
}

await selfCheck();
