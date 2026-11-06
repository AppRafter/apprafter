// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Standalone check for the controlled healthy→held fixture transition
//! (WI-845): `cd desktop && bun e2e/native/fixture-transition-check.mjs`
//! builds a fixture that STARTS healthy, drives the REAL pinned kubectl —
//! explicit owned --kubeconfig, --cache-dir, --request-timeout — through the
//! apprafter ApplicationList read, flips the phase with the fixture's own
//! in-memory setApplicationState() (no HTTP control route), and asserts the
//! same identity/mark across healthy→held→held. The kubectl children are
//! ASYNC owned spawns — the accepted fixture-check pattern, copied here, not
//! generalized (the fake API shares this event loop; spawnSync would
//! deadlock) — with SIGTERM→SIGKILL bounds, capped streams and always-waited
//! children. Actual exits, counts and every failed check print as JSON; the
//! exit code is 0 only on a full pass. Verifies the FIXTURE alone — no
//! native event generation, no restart scenario, no apprafter process.
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { createFixture, FIXTURE_TIME, privateDir, VERSION } from './fixture.mjs';

const REQUEST_TIMEOUT = '5s';
const KILL_MS = 15000; // our own hang bound: request timeout + start/parse grace
const TERM_GRACE_MS = 2000; // SIGTERM -> SIGKILL grace for a hung owned child
const STREAM_CAP = 1 << 20; // per-stream capture cap; fixture answers are tiny
// The apprafter ApplicationList read (same argv as fixture-check's accepted read).
const APPS_ARGV = ['get', 'application.apprafter.io', '-l', '', '-A', '-o', 'json'];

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
const eq = (checks, value, expected, name) =>
  check(checks, name, value === expected, `${value} (want ${expected})`);
const rfc3339 = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d+)?(Z|[+-]\d{2}:\d{2})$/;
const readyOf = (body) => body?.status?.conditions?.find((entry) => entry.type === 'Ready');
// The fixture's own error text must name the bad value AND both phase names.
const namesTheEnum = (error, bad) =>
  error instanceof TypeError &&
  error.message.includes(JSON.stringify(bad)) &&
  error.message.includes('"healthy"') &&
  error.message.includes('"held"');

async function readApps(checks, exits, label, flags) {
  const run = await runKubectl([...flags, ...APPS_ARGV]);
  exits[label] = run.status;
  if (run.error) {
    check(checks, `run ${label}`, false, `${run.error} — kubectl pinned by nix develop .#desktop`);
    return null;
  }
  if (run.ownBound ?? run.signal) {
    check(checks, `bounded ${label}`, false, `kubectl died on ${run.ownBound ?? run.signal}`);
    return null;
  }
  check(checks, `exit ${label}`, run.status === 0, `exit ${run.status}: ${run.stderr}`);
  try {
    return JSON.parse(run.stdout);
  } catch {
    check(checks, `json ${label}`, false, `stdout was not JSON: ${run.stdout.slice(0, 200)}`);
    return null;
  }
}

// kubectl flattens list reads into client-side `v1 List` envelopes whose ITEMS
// keep the served apiVersion/kind (see fixture-check.mjs).
function assertApplication(checks, label, body, healthyMetadata) {
  const held = label !== 'healthy';
  const app = body?.items?.[0];
  const ready = readyOf(app);
  eq(checks, body?.apiVersion, 'v1', `${label} envelope is kubectl-flattened v1`);
  eq(checks, body?.items?.length, 1, `${label} exactly one application`);
  eq(checks, app?.kind, 'Application', `${label} application kind`);
  eq(checks, app?.apiVersion, `apprafter.io/${VERSION}`, `${label} application apiVersion`);
  eq(checks, app?.metadata?.name, 'shop-1', `${label} application name`);
  eq(checks, app?.metadata?.namespace, 'shop', `${label} application namespace`);
  eq(checks, app?.metadata?.uid, undefined, `${label} application uid absent`);
  eq(checks, app?.metadata?.labels, undefined, `${label} registration labels absent`);
  eq(
    checks,
    JSON.stringify(app?.metadata),
    healthyMetadata,
    `${label} metadata identical across phases`,
  );
  eq(checks, ready?.status, held ? 'False' : 'True', `${label} Ready status`);
  eq(checks, ready?.lastTransitionTime, FIXTURE_TIME, `${label} stable lastTransitionTime`);
  check(
    checks,
    `${label} stamp is RFC3339`,
    rfc3339.test(ready?.lastTransitionTime ?? ''),
    ready?.lastTransitionTime,
  );
  if (held) {
    eq(checks, ready?.reason, 'AwaitingResourceClaim', `${label} Ready reason`);
    eq(checks, ready?.message, 'Fixture dependency is not ready', `${label} Ready message`);
  }
}

async function selfCheck() {
  const checks = [];
  const exits = {};
  // A bad INITIAL phase must be rejected BEFORE any resource is created: the
  // fixture's own error, and NO new root under the factory's artifacts dir.
  const artifactsDir = join(dirname(fileURLToPath(import.meta.url)), '.artifacts');
  const rootsBefore = fs.existsSync(artifactsDir) ? fs.readdirSync(artifactsDir).sort() : [];
  let initialError = null;
  try {
    await createFixture({ applicationState: 'bogus' });
  } catch (error) {
    initialError = error;
  }
  check(
    checks,
    'invalid initial state rejected naming the enum',
    initialError !== null && namesTheEnum(initialError, 'bogus'),
    initialError?.message ?? 'no error thrown',
  );
  const rootsAfter = fs.existsSync(artifactsDir) ? fs.readdirSync(artifactsDir).sort() : [];
  check(
    checks,
    'invalid initial state created no fixture root',
    JSON.stringify(rootsAfter) === JSON.stringify(rootsBefore),
    `${rootsBefore.length} -> ${rootsAfter.length} artifact entries`,
  );

  const fixture = await createFixture({ applicationState: 'healthy' });
  const { routes, applicationReads } = fixture;
  try {
    const cache = join(fixture.root, 'cache');
    privateDir(cache);
    const flags = ['--kubeconfig', fixture.kubeconfigPath, `--request-timeout=${REQUEST_TIMEOUT}`];
    flags.push('--cache-dir', cache);

    // Phase 1: healthy — its metadata is the identity baseline.
    const healthy = await readApps(checks, exits, 'healthy', flags);
    const healthyMetadata = JSON.stringify(healthy?.items?.[0]?.metadata);
    check(checks, 'healthy metadata', typeof healthyMetadata === 'string', healthyMetadata);
    assertApplication(checks, 'healthy', healthy, healthyMetadata);

    // In-memory switch (no HTTP control route), then phase 2: held.
    fixture.setApplicationState('held');
    const held = await readApps(checks, exits, 'held', flags);
    assertApplication(checks, 'held', held, healthyMetadata);

    // An invalid SWITCH must throw and preserve held; the repeated held read
    // below is that preservation's proof.
    let setterError = null;
    try {
      fixture.setApplicationState('bogus');
    } catch (error) {
      setterError = error;
    }
    check(
      checks,
      'invalid setter throws naming the enum',
      setterError !== null && namesTheEnum(setterError, 'bogus'),
      setterError?.message ?? 'no error thrown',
    );

    // Repeated held read: the mark must not mutate.
    const heldRepeat = await readApps(checks, exits, 'heldRepeat', flags);
    assertApplication(checks, 'heldRepeat', heldRepeat, healthyMetadata);

    // The ledger recorded exactly the served ApplicationList reads, in order.
    eq(
      checks,
      JSON.stringify(applicationReads),
      '[{"state":"healthy","ordinal":1},{"state":"held","ordinal":2},{"state":"held","ordinal":3}]',
      'applicationReads records {state, ordinal} in read order',
    );
    const unexpected = routes.filter((route) => route.status !== 200);
    check(checks, 'no unexpected route', unexpected.length === 0, JSON.stringify(unexpected));
    // No Inbox/credentials preseed anywhere in the owned root.
    const files = [];
    (function walk(root) {
      for (const entry of fs.readdirSync(root, { withFileTypes: true })) {
        const path = join(root, entry.name);
        if (entry.isDirectory()) walk(path);
        else files.push(path);
      }
    })(fixture.root);
    const credentials = files.filter((path) => path.endsWith('credentials.yaml'));
    check(checks, 'no credentials.yaml seeded', credentials.length === 0, credentials.join(','));
    check(
      checks,
      'dataRoot stays empty (no Inbox/event/prefs preseed)',
      fs.readdirSync(fixture.dataRoot).length === 0,
      fs.readdirSync(fixture.dataRoot).join(','),
    );

    const ok = checks.every((entry) => entry.ok);
    const counts = {
      requests: routes.length,
      applicationReads: applicationReads.length,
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
