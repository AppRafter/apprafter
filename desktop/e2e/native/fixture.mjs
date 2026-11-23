// SPDX-License-Identifier: FSL-1.1-Apache-2.0
//! Owned loopback Kubernetes fixture + Files seed (WI-840; contract in the
//! work item, asserted by fixture-check.mjs). createFixture() binds a
//! plain-JSON fake Kubernetes API on 127.0.0.1:0 and seeds a private store:
//! config.yaml (version 1, active_target native-fixture), a non-secret target
//! config.yaml (provider hetzner-cloud), NO credentials.yaml, and
//! state/<target>/.apprafter/state.json with hetzner_cloud {server_id 7,
//! server_name "fixture-node", kubeconfig_yaml} and no age fields; dataRoot
//! stays empty (prefs/identity/Inbox are the real app's writes). Everything
//! lives in a fresh mkdtemp root under this file's own .artifacts/ — no
//! CLI-chosen root, no HOME/PATH/env override; dirs 0700, files 0600; the
//! kubeconfig points ONLY at the bound loopback URL (synthetic context/user,
//! no exec auth or token); the request log records routes only — method, path
//! (query stripped), status, never headers/auth.
//!
//! Served: legacy application/json discovery (/api, /version, /api/v1, /apis,
//! /apis/<group>, /apis/<group>/v1alpha1 — kubectl's aggregated MIME never
//! negotiates, so the client falls back) plus the four NOTE1557B status reads:
//! healthy PlatformStack default in apprafter-system (Ready=True, NO
//! spec.backup — no backup ConfigMap is ever read), held shop/shop-1
//! (Ready=False / AwaitingResourceClaim / "Fixture dependency is not ready",
//! stable RFC3339 lastTransitionTime), empty Argo applications in argocd,
//! empty MigrationPlans (-A). Versions/scope come from the repo's CRDs
//! (v1alpha1, namespaced); anything else answers 404 with a Kubernetes Status
//! AND is recorded as an unexpected route.
//!
//! WI-845 adds a controlled phase for the apprafter ApplicationList read:
//! createFixture({applicationState}) starts "healthy" (shop/shop-1
//! Ready=True) or the accepted default "held" (Ready=False), and the
//! returned setApplicationState() flips the phase in memory only — there is
//! no HTTP control route. applicationReads records {state, ordinal} for
//! every served apprafter ApplicationList; the application identity
//! (metadata, no uid, no registration labels) and the FIXTURE_TIME mark are
//! phase-invariant and never mutated across reads.
//!
//! WI-989 adds the same shape for the approvals read: the MigrationPlanList
//! at /apis/apprafter.io/v1alpha1/migrationplans (`get migrationplan -A`,
//! the read apprafter status and the desktop's approvals path run) starts
//! "empty" (the known-empty baseline a later approval is new against) and
//! setMigrationPlanState("pending") flips it to exactly one plan waiting
//! for a person: shop/shop-1, classification "destructive", created at
//! FIXTURE_TIME, NO status (the controller-only-just-created shape that
//! still waits). migrationPlanReads records {state, ordinal} for every
//! served MigrationPlanList; the plan's identity bytes are phase-invariant
//! once pending and never mutated across reads.
//!
//! This module is the FACTORY alone: importing it defines the factory and
//! never starts a server, a check or a child process — those live in the
//! standalone check, `cd desktop && bun e2e/native/fixture-check.mjs`, which
//! drives the REAL pinned kubectl against a fixture from here.
import fs from 'node:fs';
import { createServer } from 'node:http';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const HERE = dirname(fileURLToPath(import.meta.url));
export const TARGET = 'native-fixture';
const ARTIFACTS_DIR = join(HERE, '.artifacts');
export const VERSION = 'v1alpha1';
export const FIXTURE_TIME = '2026-01-01T00:00:00Z'; // stable, never "now"
const CLOSE_BOUND_MS = 5000;

// Versions and scope read from the repo's CRDs (v1alpha1, namespaced).
const GROUPS = [
  {
    name: 'apprafter.io',
    resources: [
      { name: 'platformstacks', singularName: 'platformstack', kind: 'PlatformStack' },
      { name: 'applications', singularName: 'application', kind: 'Application' },
      { name: 'migrationplans', singularName: 'migrationplan', kind: 'MigrationPlan' },
    ],
  },
  {
    name: 'argoproj.io',
    resources: [{ name: 'applications', singularName: 'application', kind: 'Application' }],
  },
];
// The discovery endpoints a resolving kubectl must have requested before any
// resource read (the check proves they occurred).
export const PROOF = ['/api', '/apis', ...GROUPS.map((group) => `/apis/${group.name}/${VERSION}`)];

const condition = (type, status, reason, message) => ({
  type,
  status,
  reason,
  message,
  lastTransitionTime: FIXTURE_TIME,
});
// Healthy stack: Ready=True, backups DISABLED by absence — the status path
// must never ask for the backup ConfigMap. Held application: cli-core
// rollup.rs reads metadata and the Ready condition (recentProblems and
// status.image.pinned stay absent).
const PLATFORM_STACK = {
  apiVersion: `apprafter.io/${VERSION}`,
  kind: 'PlatformStack',
  metadata: { name: 'default', namespace: 'apprafter-system', creationTimestamp: FIXTURE_TIME },
  status: { currentVersion: '0.2.81', conditions: [condition('Ready', 'True')] },
};
const HELD_APPLICATION = {
  apiVersion: `apprafter.io/${VERSION}`,
  kind: 'Application',
  metadata: { name: 'shop-1', namespace: 'shop', creationTimestamp: FIXTURE_TIME },
  status: {
    conditions: [
      condition('Ready', 'False', 'AwaitingResourceClaim', 'Fixture dependency is not ready'),
    ],
  },
};
// The healthy twin serves the EXACT same identity — it shares the held app's
// metadata object (no uid, no registration labels: shop/shop-1) and flips
// only the Ready condition. Nothing here is mutated after module load, so
// the held reason/message and the stable FIXTURE_TIME mark survive any
// number of phase switches and repeated held reads.
const HEALTHY_APPLICATION = {
  ...HELD_APPLICATION,
  status: { conditions: [condition('Ready', 'True')] },
};
const list = (group, kind, items) => ({
  apiVersion: `${group}/${VERSION}`,
  kind,
  metadata: { resourceVersion: '1' },
  items,
});
const HELD_APPLICATIONS = list('apprafter.io', 'ApplicationList', [HELD_APPLICATION]);
const APPLICATION_LISTS = {
  healthy: list('apprafter.io', 'ApplicationList', [HEALTHY_APPLICATION]),
  held: HELD_APPLICATIONS,
};
const ARGO_APPLICATIONS = list('argoproj.io', 'ApplicationList', []);
const MIGRATION_PLANS = list('apprafter.io', 'MigrationPlanList', []);

// WI-989's pending MigrationPlan: one plan waiting for a person, the shape
// a controller-only-just-created plan reads as — no `status` at all, so
// core's pending_plans() takes it as `pending-approval`. The identity a B36
// subject needs is exactly namespace/name/creationTimestamp, all present
// and phase-invariant; the classification rides spec verbatim.
const PENDING_MIGRATION_PLAN = {
  apiVersion: `apprafter.io/${VERSION}`,
  kind: 'MigrationPlan',
  metadata: { name: 'shop-1', namespace: 'shop', creationTimestamp: FIXTURE_TIME },
  spec: { risks: { classification: 'destructive' } },
};
const PENDING_MIGRATION_PLANS = list('apprafter.io', 'MigrationPlanList', [PENDING_MIGRATION_PLAN]);
const MIGRATION_PLAN_LISTS = {
  empty: MIGRATION_PLANS,
  pending: PENDING_MIGRATION_PLANS,
};

// Exact resource paths of the four status reads, per the CRDs' scope. The
// apprafter ApplicationList is phase-dependent (APPLICATION_LISTS, chosen
// per request from the current in-memory state), so it is matched by path.
const RESOURCES = {
  '/apis/apprafter.io/v1alpha1/namespaces/apprafter-system/platformstacks/default': PLATFORM_STACK,
  '/apis/argoproj.io/v1alpha1/namespaces/argocd/applications': ARGO_APPLICATIONS,
};
const APPLICATION_READ_PATH = '/apis/apprafter.io/v1alpha1/applications';
const MIGRATION_PLAN_READ_PATH = '/apis/apprafter.io/v1alpha1/migrationplans';
const VERSION_INFO = { major: '1', minor: '31', gitVersion: 'v1.31.0-fixture' };

const apiGroup = (group) => ({
  kind: 'APIGroup',
  apiVersion: 'v1',
  name: group.name,
  versions: [{ groupVersion: `${group.name}/${VERSION}`, version: VERSION }],
  preferredVersion: { groupVersion: `${group.name}/${VERSION}`, version: VERSION },
});
const resourceList = (group) => ({
  apiVersion: 'v1',
  kind: 'APIResourceList',
  groupVersion: `${group.name}/${VERSION}`,
  resources: group.resources.map((entry) => ({
    ...entry,
    namespaced: true,
    verbs: ['get', 'list'],
  })),
});

const servedBody = (pathname, baseURL, applicationList, migrationPlanList) => {
  const address = { clientCIDR: '0.0.0.0/0', serverAddress: baseURL.slice('http://'.length) };
  if (pathname === '/api')
    return { kind: 'APIVersions', versions: ['v1'], serverAddressByClientCIDRs: [address] };
  if (pathname === '/version') return VERSION_INFO;
  if (pathname === '/api/v1') {
    return { apiVersion: 'v1', kind: 'APIResourceList', groupVersion: 'v1', resources: [] };
  }
  if (pathname === '/apis')
    return { kind: 'APIGroupList', apiVersion: 'v1', groups: GROUPS.map(apiGroup) };
  const group = GROUPS.find((g) =>
    [`/apis/${g.name}`, `/apis/${g.name}/${VERSION}`].includes(pathname),
  );
  if (group) return pathname === `/apis/${group.name}` ? apiGroup(group) : resourceList(group);
  if (pathname === APPLICATION_READ_PATH) return applicationList;
  if (pathname === MIGRATION_PLAN_READ_PATH) return migrationPlanList;
  return RESOURCES[pathname] ?? null;
};

const kubernetesFailure = () => ({
  kind: 'Status',
  apiVersion: 'v1',
  status: 'Failure',
  message: 'the server could not find the requested resource',
  reason: 'NotFound',
  code: 404,
});

export const privateDir = (path) => {
  fs.mkdirSync(path, { recursive: true });
  fs.chmodSync(path, 0o700);
};
const privateFile = (path, body) => {
  fs.writeFileSync(path, body, { mode: 0o600 });
  fs.chmodSync(path, 0o600); // umask-independent, like the CLI's owner-only writes
};

const kubeconfigYaml = (baseURL) => `apiVersion: v1
kind: Config
clusters:
- name: fixture-cluster
  cluster:
    server: ${baseURL}
contexts:
- name: fixture-context
  context:
    cluster: fixture-cluster
    user: fixture-user
current-context: fixture-context
users:
- name: fixture-user
  user: {}
`;

const seedStore = (storeRoot, kubeconfig) => {
  // Every level is made and chmodded explicitly: a single recursive mkdir
  // would leave the intermediate directories at the umask's mode, not 0700.
  const dirs = [
    storeRoot,
    join(storeRoot, 'targets'),
    join(storeRoot, 'targets', TARGET),
    join(storeRoot, 'state'),
    join(storeRoot, 'state', TARGET),
    join(storeRoot, 'state', TARGET, '.apprafter'),
  ];
  for (const dir of dirs) privateDir(dir);
  privateFile(join(storeRoot, 'config.yaml'), `version: 1\nactive_target: ${TARGET}\n`);
  privateFile(join(storeRoot, 'targets', TARGET, 'config.yaml'), 'provider: hetzner-cloud\n');
  const state = {
    hetzner_cloud: { server_id: 7, server_name: 'fixture-node', kubeconfig_yaml: kubeconfig },
  };
  const statePath = join(storeRoot, 'state', TARGET, '.apprafter', 'state.json');
  privateFile(statePath, `${JSON.stringify(state, null, 2)}\n`);
};

// Exactly two phases, validated BEFORE any resource is created — at
// construction (a bad name must not build even the artifacts dir or a root)
// and at every in-memory switch (a rejected switch must leave the current
// phase serving). The same shape guards WI-989's migration-plan phase.
const assertApplicationState = (state) => {
  if (state !== 'healthy' && state !== 'held') {
    throw new TypeError(
      `applicationState must be "healthy" or "held", got ${JSON.stringify(state)}`,
    );
  }
};
const assertMigrationPlanState = (state) => {
  if (state !== 'empty' && state !== 'pending') {
    throw new TypeError(
      `migrationPlanState must be "empty" or "pending", got ${JSON.stringify(state)}`,
    );
  }
};

export async function createFixture({
  applicationState = 'held',
  migrationPlanState = 'empty',
} = {}) {
  assertApplicationState(applicationState); // before even the artifacts dir
  assertMigrationPlanState(migrationPlanState); // likewise: nothing built on a bad name
  let state = applicationState; // read per request: a switch affects only later responses
  const applicationReads = []; // { state, ordinal } — the apprafter ApplicationList ledger
  let planState = migrationPlanState; // read per request, like the application phase
  const migrationPlanReads = []; // { state, ordinal } — the MigrationPlanList ledger
  fs.mkdirSync(ARTIFACTS_DIR, { recursive: true });
  fs.chmodSync(ARTIFACTS_DIR, 0o700);
  const root = fs.mkdtempSync(join(ARTIFACTS_DIR, 'fixture-'));
  fs.chmodSync(root, 0o700);
  const storeRoot = join(root, 'store');
  const dataRoot = join(root, 'data');
  const routes = [];
  const server = createServer((req, res) => {
    const { pathname } = new URL(req.url, 'http://127.0.0.1');
    const body = servedBody(
      pathname,
      baseURL,
      APPLICATION_LISTS[state],
      MIGRATION_PLAN_LISTS[planState],
    );
    const status = body === null ? 404 : 200;
    routes.push({ method: req.method ?? 'GET', path: pathname, status });
    // Read ledgers: ONLY the actual per-resource list routes, each stamped
    // with the phase that produced THIS response.
    if (pathname === APPLICATION_READ_PATH) {
      applicationReads.push({ state, ordinal: applicationReads.length + 1 });
    }
    if (pathname === MIGRATION_PLAN_READ_PATH) {
      migrationPlanReads.push({ state: planState, ordinal: migrationPlanReads.length + 1 });
    }
    res.writeHead(status, { 'Content-Type': 'application/json' });
    res.end(JSON.stringify(body ?? kubernetesFailure()));
  });
  await new Promise((resolve, reject) =>
    server.once('error', reject).listen(0, '127.0.0.1', resolve),
  );
  const port = server.address().port;
  const baseURL = `http://127.0.0.1:${port}`;
  const kubeconfigPath = join(root, 'kubeconfig.yaml');
  const kubeconfig = kubeconfigYaml(baseURL);
  privateFile(kubeconfigPath, kubeconfig);
  seedStore(storeRoot, kubeconfig);
  privateDir(dataRoot); // stays empty: the real app writes prefs/identity/Inbox itself
  // Bounded close: keep-alive sockets go first, a timer is the hard stop, and
  // the owned root is removed synchronously AFTER the server stopped (small
  // tree, no serving left to block).
  const close = async () => {
    const stopped = new Promise((resolve) => server.close(resolve));
    try {
      server.closeAllConnections(); // end keep-alive sockets so close() is not kept waiting
    } catch {}
    const bound = new Promise((resolve) => setTimeout(resolve, CLOSE_BOUND_MS).unref?.());
    await Promise.race([stopped, bound]);
    fs.rmSync(root, { recursive: true, force: true });
  };
  return {
    root,
    storeRoot,
    dataRoot,
    kubeconfigPath,
    baseURL,
    port,
    routes,
    applicationReads,
    migrationPlanReads,
    // In-memory phase switch only: no HTTP control route, no product write.
    // Invalid names throw and leave the current phase serving.
    setApplicationState(next) {
      assertApplicationState(next);
      state = next;
    },
    // The same in-memory contract for the approvals read's plan list.
    setMigrationPlanState(next) {
      assertMigrationPlanState(next);
      planState = next;
    },
    close,
  };
}
