// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// WI-1183 — Complete isolated Linux WebView acceptance journey for D.7 Approvals:
//   1. Real test-build desktop session on owned Xvfb + private D-Bus + WebKitWebDriver,
//      test-build fake OS auth, private 0700/0600 store, loopback Kubernetes API only.
//   2. Unlocks -> opens native-fixture tab -> clicks Approvals section nav -> sees all
//      5 MigrationPlans (application, app-in-system, equal-name sourcecredential,
//      platform-upgrade, platform-denied).
//   3. Approves shop/shop-1 through Approve… -> ConfirmDialog (OS password gesture via
//      test-build fake auth) -> Check status -> verified phase=approved and 1 conditional
//      status PATCH on the wire.
//   4. Inspects apprafter-system/app-in-system (no Reject…, verbatim ADR 0027 rule, 0 writes)
//      and equal-name other/shop-1 (sourcecredential, no Reject…, verbatim ADR 0039 rule,
//      0 writes).
//   5. Rejects apprafter-system/platform-upgrade through Reject… -> ConfirmDialog (OS
//      gesture) -> Check status -> verified phase=rejected and conditional status PATCH.
//   6. Attempts Reject… on apprafter-system/platform-denied -> loopback returns HTTP 403
//      Forbidden -> receipt surfaces denied (forbidden) with zero retries -> Check status
//      confirms pending-approval untouched.
//
// Usage (from desktop/, inside nix develop .#desktop):
//   bun e2e/native/d7-approvals-journey.mjs --application <abs built binary>

import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import { createServer } from 'node:http';
import path from 'node:path';
import {
  awaitDriverReady,
  fixtureEnv,
  LOCK_FIELD,
  LOCK_SCREEN,
  ownedAddressOf,
  startAppSession,
  startBusDriverGroup,
  writeBusConf,
} from './approval-bus/session.mjs';
import { confirmPlan, makeSayer, makeUi } from './d6-kind-ui.mjs';
import { FIXTURE_TIME, PROOF, privateDir, TARGET, VERSION } from './fixture.mjs';
import { onPath } from './native-session.mjs';
import { stopGroup, waitFor } from './smoke-process.mjs';

const HERE = import.meta.dirname;
const BASE = path.join(HERE, '.artifacts');
const PASSWORD = 'apprafter-native-journey-password';
const TOOLS = [
  'xvfb-run',
  'dbus-run-session',
  'dbus-daemon',
  'tauri-driver',
  'WebKitWebDriver',
  'kubectl',
];

const COLD_START_BOUND = 45_000;
const ADDRESS_BOUND = 15_000;
const READ_BOUND = 25_000;
const DIALOG_BOUND = 25_000;
const CLOSE_BOUND_MS = 5_000;

const APPROVED_SPEC_HASH =
  'sha256:0f2c7a9f01d53b8e6a4c6f0b9d2e5a8c1f4b7d0e3a6c9f2b5e8d1a4c7f0b3e6d';
const APPLICATION_REJECT_RULE =
  'application-scope MigrationPlans cannot be rejected; revert the Git commit in your application repo and let the Application reconciler supersede this plan (ADR 0027)';
const SOURCECREDENTIAL_REJECT_RULE =
  'sourcecredential-scope MigrationPlans cannot be rejected; re-widen the SourceCredential coverage in your spec and let the SourceCredential reconciler supersede this plan (ADR 0039). sourcecredential-scope plans are approve-only';

function parseArgs(argv) {
  let application = null;
  for (let i = 0; i < argv.length; i += 1) {
    if (argv[i] === '--application' && argv[i + 1]) {
      application = argv[i + 1];
      i += 1;
    } else {
      console.error(`unknown or incomplete flag: ${argv[i]}`);
      return null;
    }
  }
  if (!application || !path.isAbsolute(application)) {
    console.error('--application requires an absolute path to the built apprafter-desktop');
    return null;
  }
  return { application };
}

function gitSha() {
  const out = spawnSync('git', ['rev-parse', '--short', 'HEAD'], { encoding: 'utf8' });
  return out.status === 0 ? out.stdout.trim() : null;
}

const privateFile = (filePath, body) => {
  fs.writeFileSync(filePath, body, { mode: 0o600 });
  fs.chmodSync(filePath, 0o600);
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

const statusFailure = (code, reason, message, details) => ({
  kind: 'Status',
  apiVersion: 'v1',
  metadata: {},
  status: 'Failure',
  message,
  reason,
  ...(details !== undefined ? { details } : {}),
  code,
});

function initialPlans() {
  return [
    {
      apiVersion: `apprafter.io/${VERSION}`,
      kind: 'MigrationPlan',
      metadata: {
        name: 'shop-1',
        namespace: 'shop',
        uid: 'uid-app-1',
        resourceVersion: '101',
        creationTimestamp: FIXTURE_TIME,
      },
      spec: {
        scope: {
          type: 'application',
          application: { ref: { name: 'shop-1', namespace: 'shop' }, environment: 'production' },
        },
        trigger: {
          type: 'application-source-change',
          field: 'application.spec.source.targetRevision',
          from: 'main',
          to: 'release/2',
          approvedSpecHash: APPROVED_SPEC_HASH,
        },
        risks: {
          classification: 'destructive',
          classifications: ['destructive', 'additive'],
          estimatedDowntime: '5m',
          dataVolume: '12GiB',
          reversible: false,
          requiresFullBackup: true,
        },
        changes: [
          {
            type: 'DatabaseColumnDrop',
            field: 'orders.legacy_note',
            classification: 'destructive',
            severity: 2,
            from: 'text',
            to: null,
          },
          {
            type: 'DatabaseIndexCreate',
            field: 'orders.placed_at',
            classification: 'additive',
            severity: 0,
          },
        ],
        plan: [
          {
            step: 1,
            action: 'snapshot database orders',
            estimatedDuration: '1m',
            reversible: true,
          },
          {
            step: 2,
            action: 'drop column orders.legacy_note',
            estimatedDuration: '4m',
            reversible: false,
          },
        ],
      },
      status: { phase: 'pending-approval' },
    },
    {
      apiVersion: `apprafter.io/${VERSION}`,
      kind: 'MigrationPlan',
      metadata: {
        name: 'app-in-system',
        namespace: 'apprafter-system',
        uid: 'uid-app-sys',
        resourceVersion: '102',
        creationTimestamp: FIXTURE_TIME,
      },
      spec: {
        scope: {
          type: 'application',
          application: {
            ref: { name: 'app-in-system', namespace: 'apprafter-system' },
            environment: 'production',
          },
        },
        trigger: {
          type: 'application-source-change',
          field: 'application.spec.source.targetRevision',
          from: 'v1',
          to: 'v2',
          approvedSpecHash: APPROVED_SPEC_HASH,
        },
        risks: {
          classification: 'breaking',
          classifications: ['breaking'],
          reversible: false,
          requiresFullBackup: true,
        },
        changes: [
          {
            type: 'ConfigRemove',
            field: 'env.LEGACY_MODE',
            classification: 'breaking',
            severity: 3,
            from: 'true',
          },
        ],
        plan: [
          {
            step: 1,
            action: 'update workload environment',
            estimatedDuration: '30s',
            reversible: true,
          },
        ],
      },
      status: { phase: 'pending-approval' },
    },
    {
      apiVersion: `apprafter.io/${VERSION}`,
      kind: 'MigrationPlan',
      metadata: {
        name: 'shop-1',
        namespace: 'other',
        uid: 'uid-sc-1',
        resourceVersion: '301',
        creationTimestamp: FIXTURE_TIME,
      },
      spec: {
        scope: {
          type: 'sourcecredential',
          sourcecredential: { ref: { name: 'github-deploy-key', namespace: 'other' } },
        },
        trigger: {
          type: 'source-credential-change',
          field: 'spec.repositories',
          from: ['org/shop'],
          to: ['org/other'],
          approvedSpecHash: APPROVED_SPEC_HASH,
        },
        risks: {
          classification: 'destructive',
          classifications: ['destructive'],
          reversible: true,
          requiresFullBackup: false,
        },
        changes: [
          {
            type: 'CredentialScopeNarrow',
            field: 'spec.repositories',
            classification: 'destructive',
            severity: 2,
            from: 'org/shop',
            to: 'org/other',
          },
        ],
        plan: [
          {
            step: 1,
            action: 'reconcile SourceCredential scope',
            estimatedDuration: '15s',
            reversible: true,
          },
        ],
      },
      status: { phase: 'pending-approval' },
    },
    {
      apiVersion: `apprafter.io/${VERSION}`,
      kind: 'MigrationPlan',
      metadata: {
        name: 'platform-upgrade',
        namespace: 'apprafter-system',
        uid: 'uid-plat-1',
        resourceVersion: '201',
        creationTimestamp: FIXTURE_TIME,
      },
      spec: {
        scope: {
          type: 'platform',
          platform: { components: ['cilium', 'argocd'] },
        },
        trigger: {
          type: 'platform-upgrade',
          field: 'spec.version',
          from: '0.2.80',
          to: '0.2.81',
          approvedSpecHash: APPROVED_SPEC_HASH,
        },
        risks: {
          classification: 'breaking',
          classifications: ['breaking'],
          estimatedDowntime: '2m',
          dataVolume: '4GiB',
          reversible: false,
          requiresFullBackup: true,
        },
        changes: [
          {
            type: 'ControlPlaneUpgrade',
            field: 'platform.components.cilium',
            classification: 'breaking',
            severity: 3,
            from: '1.16.0',
            to: '1.17.0',
          },
        ],
        plan: [
          {
            step: 1,
            action: 'snapshot control plane state',
            estimatedDuration: '1m',
            reversible: true,
          },
          {
            step: 2,
            action: 'upgrade cilium and argocd components',
            estimatedDuration: '2m',
            reversible: false,
          },
        ],
      },
      status: { phase: 'pending-approval' },
    },
    {
      apiVersion: `apprafter.io/${VERSION}`,
      kind: 'MigrationPlan',
      metadata: {
        name: 'platform-denied',
        namespace: 'apprafter-system',
        uid: 'uid-plat-deny',
        resourceVersion: '202',
        creationTimestamp: FIXTURE_TIME,
      },
      spec: {
        scope: {
          type: 'platform',
          platform: { components: ['cilium'] },
        },
        trigger: {
          type: 'platform-upgrade',
          field: 'spec.components.cilium',
          from: '1.17.0',
          to: '1.18.0',
          approvedSpecHash: APPROVED_SPEC_HASH,
        },
        risks: {
          classification: 'breaking',
          classifications: ['breaking'],
          reversible: false,
          requiresFullBackup: false,
        },
        changes: [
          {
            type: 'PolicyChange',
            field: 'platform.components.cilium',
            classification: 'breaking',
            severity: 3,
          },
        ],
        plan: [
          {
            step: 1,
            action: 'attempt denied platform upgrade',
            estimatedDuration: '1m',
            reversible: false,
          },
        ],
      },
      status: { phase: 'pending-approval' },
    },
  ];
}

async function createD7Fixture() {
  const plans = initialPlans();
  const routes = [];
  const patches = [];

  const groups = [
    {
      name: 'apprafter.io',
      resources: [
        {
          name: 'platformstacks',
          singularName: 'platformstack',
          kind: 'PlatformStack',
          verbs: ['get', 'list'],
        },
        {
          name: 'applications',
          singularName: 'application',
          kind: 'Application',
          verbs: ['get', 'list'],
        },
        {
          name: 'migrationplans',
          singularName: 'migrationplan',
          kind: 'MigrationPlan',
          verbs: ['get', 'list', 'patch', 'update'],
        },
        {
          name: 'migrationplans/status',
          singularName: '',
          kind: 'MigrationPlan',
          verbs: ['get', 'patch', 'update'],
        },
      ],
    },
    {
      name: 'argoproj.io',
      resources: [
        {
          name: 'applications',
          singularName: 'application',
          kind: 'Application',
          verbs: ['get', 'list'],
        },
      ],
    },
  ];

  const platformStack = {
    apiVersion: `apprafter.io/${VERSION}`,
    kind: 'PlatformStack',
    metadata: { name: 'default', namespace: 'apprafter-system', creationTimestamp: FIXTURE_TIME },
    status: {
      currentVersion: '0.2.81',
      conditions: [
        {
          type: 'Ready',
          status: 'True',
          reason: 'Ready',
          message: 'All platform components ready',
          lastTransitionTime: FIXTURE_TIME,
        },
      ],
    },
  };

  const MIGRATION_PLAN_LIST = '/apis/apprafter.io/v1alpha1/migrationplans';
  const MIGRATION_PLAN_POINT =
    /^\/apis\/apprafter\.io\/v1alpha1\/namespaces\/([^/]+)\/migrationplans\/([^/]+)$/;
  const MIGRATION_PLAN_STATUS =
    /^\/apis\/apprafter\.io\/v1alpha1\/namespaces\/([^/]+)\/migrationplans\/([^/]+)\/status$/;

  fs.mkdirSync(BASE, { recursive: true });
  fs.chmodSync(BASE, 0o700);
  const root = fs.mkdtempSync(path.join(BASE, 'd7-fixture-'));
  fs.chmodSync(root, 0o700);
  const storeRoot = path.join(root, 'store');
  const dataRoot = path.join(root, 'data');

  const server = createServer(async (req, res) => {
    const chunks = [];
    for await (const chunk of req) chunks.push(chunk);
    const rawBody = Buffer.concat(chunks).toString('utf8');
    const method = req.method ?? 'GET';
    const { pathname } = new URL(req.url ?? '/', 'http://127.0.0.1');

    const respond = (code, body) => {
      routes.push({ method, path: pathname, status: code });
      res.writeHead(code, { 'Content-Type': 'application/json' });
      res.end(JSON.stringify(body));
    };

    const statusMatch = MIGRATION_PLAN_STATUS.exec(pathname);
    if (statusMatch !== null) {
      const [, ns, name] = statusMatch;
      const plan = plans.find((p) => p.metadata.namespace === ns && p.metadata.name === name);
      if (method === 'GET') {
        return respond(
          plan ? 200 : 404,
          plan ?? statusFailure(404, 'NotFound', `migrationplans.apprafter.io "${name}" not found`),
        );
      }
      if (method === 'PATCH') {
        let parsed = null;
        try {
          parsed = JSON.parse(rawBody);
        } catch {
          patches.push({ method, path: pathname, status: 400, body: rawBody });
          return respond(400, statusFailure(400, 'BadRequest', 'invalid JSON patch body'));
        }
        if (plan === undefined) {
          patches.push({ method, path: pathname, status: 404, body: parsed });
          return respond(
            404,
            statusFailure(404, 'NotFound', `migrationplans.apprafter.io "${name}" not found`),
          );
        }
        if (ns === 'apprafter-system' && name === 'platform-denied') {
          patches.push({ method, path: pathname, status: 403, body: parsed });
          return respond(
            403,
            statusFailure(
              403,
              'Forbidden',
              'migrationplans.apprafter.io "platform-denied" is forbidden: User "fixture-user" cannot patch resource "migrationplans/status" in API group "apprafter.io" in the namespace "apprafter-system"',
              { group: 'apprafter.io', kind: 'migrationplans', name: 'platform-denied' },
            ),
          );
        }
        if (
          parsed?.metadata?.uid !== plan.metadata.uid ||
          parsed?.metadata?.resourceVersion !== plan.metadata.resourceVersion
        ) {
          patches.push({ method, path: pathname, status: 409, body: parsed });
          return respond(
            409,
            statusFailure(
              409,
              'Conflict',
              `Operation cannot be fulfilled on migrationplans.apprafter.io "${name}": the object has been modified`,
            ),
          );
        }
        const phase = parsed?.status?.phase;
        if (phase !== 'approved' && phase !== 'rejected') {
          patches.push({ method, path: pathname, status: 422, body: parsed });
          return respond(
            422,
            statusFailure(422, 'Invalid', `unexpected status.phase in patch: ${String(phase)}`),
          );
        }
        plan.status = { ...(plan.status ?? {}), phase };
        plan.metadata.resourceVersion = String(Number(plan.metadata.resourceVersion) + 1);
        patches.push({ method, path: pathname, status: 200, body: parsed });
        return respond(200, plan);
      }
      patches.push({ method, path: pathname, status: 405, body: rawBody });
      return respond(405, statusFailure(405, 'MethodNotAllowed', `method ${method} not allowed`));
    }

    const pointMatch = MIGRATION_PLAN_POINT.exec(pathname);
    if (pointMatch !== null) {
      const [, ns, name] = pointMatch;
      if (method !== 'GET') {
        patches.push({ method, path: pathname, status: 422, body: rawBody });
        return respond(
          422,
          statusFailure(
            422,
            'Invalid',
            'status writes must target migrationplans/status subresource',
          ),
        );
      }
      const plan = plans.find((p) => p.metadata.namespace === ns && p.metadata.name === name);
      return respond(
        plan ? 200 : 404,
        plan ?? statusFailure(404, 'NotFound', `migrationplans.apprafter.io "${name}" not found`),
      );
    }

    if (pathname === MIGRATION_PLAN_LIST) {
      return respond(200, {
        apiVersion: `apprafter.io/${VERSION}`,
        kind: 'MigrationPlanList',
        metadata: { resourceVersion: '1' },
        items: plans,
      });
    }
    if (
      pathname === '/apis/apprafter.io/v1alpha1/namespaces/apprafter-system/platformstacks/default'
    ) {
      return respond(200, platformStack);
    }
    if (pathname === '/apis/apprafter.io/v1alpha1/applications') {
      return respond(200, {
        apiVersion: `apprafter.io/${VERSION}`,
        kind: 'ApplicationList',
        metadata: { resourceVersion: '1' },
        items: [],
      });
    }
    if (pathname === '/apis/argoproj.io/v1alpha1/namespaces/argocd/applications') {
      return respond(200, {
        apiVersion: `argoproj.io/${VERSION}`,
        kind: 'ApplicationList',
        metadata: { resourceVersion: '1' },
        items: [],
      });
    }

    const address = { clientCIDR: '0.0.0.0/0', serverAddress: baseURL.slice('http://'.length) };
    if (pathname === '/api') {
      return respond(200, {
        kind: 'APIVersions',
        versions: ['v1'],
        serverAddressByClientCIDRs: [address],
      });
    }
    if (pathname === '/version') {
      return respond(200, { major: '1', minor: '31', gitVersion: 'v1.31.0-fixture' });
    }
    if (pathname === '/api/v1') {
      return respond(200, {
        apiVersion: 'v1',
        kind: 'APIResourceList',
        groupVersion: 'v1',
        resources: [],
      });
    }
    if (pathname === '/apis') {
      return respond(200, {
        kind: 'APIGroupList',
        apiVersion: 'v1',
        groups: groups.map((g) => ({
          kind: 'APIGroup',
          apiVersion: 'v1',
          name: g.name,
          versions: [{ groupVersion: `${g.name}/${VERSION}`, version: VERSION }],
          preferredVersion: { groupVersion: `${g.name}/${VERSION}`, version: VERSION },
        })),
      });
    }
    const group = groups.find((g) =>
      [`/apis/${g.name}`, `/apis/${g.name}/${VERSION}`].includes(pathname),
    );
    if (group) {
      if (pathname === `/apis/${group.name}`) {
        return respond(200, {
          kind: 'APIGroup',
          apiVersion: 'v1',
          name: group.name,
          versions: [{ groupVersion: `${group.name}/${VERSION}`, version: VERSION }],
          preferredVersion: { groupVersion: `${group.name}/${VERSION}`, version: VERSION },
        });
      }
      return respond(200, {
        apiVersion: 'v1',
        kind: 'APIResourceList',
        groupVersion: `${group.name}/${VERSION}`,
        resources: group.resources.map((entry) => ({
          ...entry,
          namespaced: true,
        })),
      });
    }
    return respond(
      404,
      statusFailure(404, 'NotFound', 'the server could not find the requested resource'),
    );
  });

  await new Promise((resolve, reject) =>
    server.once('error', reject).listen(0, '127.0.0.1', resolve),
  );
  const port = server.address().port;
  const baseURL = `http://127.0.0.1:${port}`;
  const kubeconfigPath = path.join(root, 'kubeconfig.yaml');
  const kubeconfig = kubeconfigYaml(baseURL);
  privateFile(kubeconfigPath, kubeconfig);

  for (const dir of [
    storeRoot,
    path.join(storeRoot, 'targets'),
    path.join(storeRoot, 'targets', TARGET),
    path.join(storeRoot, 'state'),
    path.join(storeRoot, 'state', TARGET),
    path.join(storeRoot, 'state', TARGET, '.apprafter'),
  ]) {
    privateDir(dir);
  }
  privateFile(path.join(storeRoot, 'config.yaml'), `version: 1\nactive_target: ${TARGET}\n`);
  privateFile(path.join(storeRoot, 'targets', TARGET, 'config.yaml'), 'provider: hetzner-cloud\n');
  privateFile(
    path.join(storeRoot, 'state', TARGET, '.apprafter', 'state.json'),
    `${JSON.stringify({ hetzner_cloud: { server_id: 7, server_name: 'fixture-node', kubeconfig_yaml: kubeconfig } }, null, 2)}\n`,
  );
  privateDir(dataRoot);

  const close = async () => {
    const stopped = new Promise((resolve) => server.close(resolve));
    try {
      server.closeAllConnections();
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
    patches,
    plans,
    PROOF,
    close,
  };
}

const PROBE_APPROVALS = `const visible = (el) => !!(el && el.offsetParent !== null);
const norm = (s) => (s ?? '').replace(/\\s+/g, ' ').trim();
const queueItems = [...document.querySelectorAll('nav[aria-label="Migration plans"] button.approvals-item')]
  .filter(visible)
  .map((b) => ({
    label: b.getAttribute('aria-label') ?? '',
    text: norm(b.textContent),
  }));
const detailPane = [...document.querySelectorAll('.approvals-detail-pane')].find(visible) ?? null;
const detailText = detailPane ? norm(detailPane.innerText) : '';
const detailTitle = detailPane ? norm(detailPane.querySelector('.approvals-detail-title')?.textContent) : '';
const detailButtons = detailPane
  ? [...detailPane.querySelectorAll('button')].filter(visible).map((b) => norm(b.textContent))
  : [];
const detailCallouts = detailPane
  ? [...detailPane.querySelectorAll('.callout')].filter(visible).map((c) => norm(c.textContent))
  : [];
const detailCode = detailPane
  ? [...detailPane.querySelectorAll('code')].filter(visible).map((c) => norm(c.textContent))
  : [];
const dialogs = [...document.querySelectorAll('[role="dialog"],[role="alertdialog"]')]
  .filter((e) => visible(e) && !e.closest('[inert]'))
  .map((d) => norm(d.innerText));
return JSON.stringify({
  queueItems,
  detailTitle,
  detailText,
  detailButtons,
  detailCallouts,
  detailCode,
  dialogs,
});`;

async function probeApprovals(ui) {
  const raw = await ui.dom(PROBE_APPROVALS);
  return JSON.parse(raw ?? '{}');
}

async function selectQueuePlan(app, ui, address, expectedText = []) {
  const clicked = await app.query('POST', '/execute/sync', {
    script: `const visible = (el) => !!(el && el.offsetParent !== null);
const target = ${JSON.stringify(address)};
const btn = [...document.querySelectorAll('nav[aria-label="Migration plans"] button.approvals-item')]
  .filter(visible)
  .find((b) => b.getAttribute('aria-label') === target);
if (!btn || btn.disabled) return 'missing';
btn.scrollIntoView({ block: 'center', behavior: 'instant' });
btn.click();
return 'clicked';`,
    args: [],
  });
  if (clicked !== 'clicked') {
    throw new Error(`queue item ${address} could not be clicked: ${clicked}`);
  }
  return await waitFor(
    async () => {
      const view = await probeApprovals(ui);
      if (view.detailTitle !== address) return false;
      if (view.detailButtons.length === 0 && !view.detailText.includes('Plan address'))
        return false;
      if (!expectedText.every((snippet) => view.detailText.includes(snippet))) return false;
      return view;
    },
    READ_BOUND,
    `detail pane ready for ${address}`,
  );
}

async function main() {
  const args = parseArgs(process.argv.slice(2));
  if (args === null) process.exit(2);
  const missing = TOOLS.filter((name) => !onPath(name));
  if (missing.length > 0) {
    console.error(`missing devshell tooling on PATH: ${missing.join(', ')}`);
    process.exit(3);
  }

  fs.mkdirSync(BASE, { recursive: true });
  fs.chmodSync(BASE, 0o700);
  const evidence = fs.mkdtempSync(path.join(BASE, 'd7-journey-'));
  fs.chmodSync(evidence, 0o700);
  fs.mkdirSync('/tmp/apprafter-e2e', { recursive: true });
  const busDir = fs.mkdtempSync('/tmp/apprafter-e2e/wi1183-bus-');
  fs.chmodSync(busDir, 0o700);
  const runtimeDir = path.join(busDir, 'runtime');
  fs.mkdirSync(runtimeDir, { recursive: true });
  fs.chmodSync(runtimeDir, 0o700);

  const assertions = [];
  const say = makeSayer(assertions);
  const exits = {};
  const results = {
    scope:
      'WI-1183 isolated Linux WebView D.7 approvals acceptance walk (test-build fake OS auth + loopback K8s API)',
    application: args.application,
    productSha: gitSha(),
    evidenceDir: evidence,
    assertions,
    exits,
  };
  const resultPath = path.join(evidence, 'results.json');
  let exitCode = 1;
  let fixture = null;
  let group = null;
  let app = null;

  try {
    fixture = await createD7Fixture();
    const storeRoot = { root: fixture.root, store: fixture.storeRoot, data: fixture.dataRoot };
    const addressFile = path.join(busDir, 'address');
    const busConf = path.join(busDir, 'bus.conf');
    writeBusConf(busDir, busConf);
    group = await startBusDriverGroup({
      log: path.join(evidence, 'driver.log'),
      addressFile,
      busConf,
      env: fixtureEnv(storeRoot, PASSWORD, runtimeDir),
    });
    const rawAddress = await waitFor(
      () => {
        try {
          const text = fs.readFileSync(addressFile, 'utf8');
          return text.includes('unix:') ? text : false;
        } catch {
          return false;
        }
      },
      ADDRESS_BOUND,
      'the private bus address file',
    );
    const owned = ownedAddressOf(rawAddress, busDir);
    if (owned.error !== undefined) throw new Error(`bus refused: ${owned.error}`);
    await awaitDriverReady(group);
    app = await startAppSession({
      application: args.application,
      fixture: { root: storeRoot.root, store: storeRoot.store, data: storeRoot.data },
      password: PASSWORD,
      group,
    });
    const ui = await makeUi(app, { results });

    // Unlock and open native-fixture tab -> Approvals section
    const field = await app.find(LOCK_FIELD, COLD_START_BOUND);
    await app.typeText(field, PASSWORD);
    await app.enterUnlock(field);
    await app.gone(LOCK_SCREEN);
    say('unlocked test-build desktop session cleanly', true, 'enter');

    const openTab = await app.findUsing(
      'xpath',
      `//button[@aria-label='Open ${TARGET}']`,
      READ_BOUND,
    );
    await ui.pressElement(openTab, `Open ${TARGET}`);
    await waitFor(
      async () => {
        const view = await ui.probe();
        return (view.titles ?? []).includes('Overview');
      },
      READ_BOUND,
      'target Overview loaded',
    );

    await ui.clickButton(/^Approvals$/, 'Approvals nav entry', { timeoutMs: READ_BOUND });
    const listView = await waitFor(
      async () => {
        const view = await probeApprovals(ui);
        return (view.queueItems ?? []).length === 5 ? view : false;
      },
      READ_BOUND,
      'all 5 MigrationPlans in queue',
    );
    const labels = listView.queueItems.map((i) => i.label);
    const expectedLabels = [
      'shop/shop-1',
      'apprafter-system/app-in-system',
      'other/shop-1',
      'apprafter-system/platform-upgrade',
      'apprafter-system/platform-denied',
    ];
    say(
      'queue lists all 5 plans across namespaces including equal names shop/shop-1 and other/shop-1',
      expectedLabels.every((l) => labels.includes(l)) && labels.length === 5,
      JSON.stringify(labels),
    );
    await app.captureTo(path.join(evidence, '01-list-all-five.png')).catch(() => {});

    // Stage A — Approve shop/shop-1 with OS gesture (test-build password confirmation)
    const shopView = await selectQueuePlan(app, ui, 'shop/shop-1', [APPROVED_SPEC_HASH]);
    say(
      'shop/shop-1 detail shows exact identity, approvedSpecHash, null vs —, and Approve… without Reject…',
      shopView.detailButtons.includes('Approve…') &&
        !shopView.detailButtons.includes('Reject…') &&
        shopView.detailCode.includes('null') &&
        shopView.detailText.includes('DatabaseColumnDrop') &&
        shopView.detailCallouts.some((c) => c.includes(APPLICATION_REJECT_RULE)),
      JSON.stringify({ buttons: shopView.detailButtons, code: shopView.detailCode.slice(0, 10) }),
    );

    await ui.clickButton(/^Approve…$/, 'Approve shop/shop-1', { timeoutMs: READ_BOUND });
    const approveConfirm = await confirmPlan(app, ui, {
      confirmLabel: 'Approve plan',
      password: PASSWORD,
      timeoutMs: DIALOG_BOUND,
    });
    say(
      'approve ConfirmDialog required OS confirmation field and carried shop/shop-1 + hash',
      approveConfirm.dialog === true &&
        approveConfirm.passwordTyped === true &&
        approveConfirm.previewText.includes('shop/shop-1') &&
        approveConfirm.previewText.includes(APPROVED_SPEC_HASH),
      JSON.stringify({
        dialog: approveConfirm.dialog,
        passwordTyped: approveConfirm.passwordTyped,
      }),
    );

    const approveReceipt = await waitFor(
      async () => {
        const view = await probeApprovals(ui);
        return (
          view.dialogs.find(
            (d) => d.includes('Approval recorded') || d.includes('status.phase = approved'),
          ) ?? false
        );
      },
      DIALOG_BOUND,
      'approval recorded receipt dialog',
    );
    say(
      'approve receipt confirms status.phase = approved recorded',
      true,
      approveReceipt.slice(0, 220),
    );
    await ui.clickButton(/^Check status$/, 'Check status after approve', {
      scope: 'dialog',
      timeoutMs: DIALOG_BOUND,
    });

    const shopAfter = await waitFor(
      async () => {
        const view = await probeApprovals(ui);
        const row = view.queueItems.find((i) => i.label === 'shop/shop-1');
        return view.dialogs.length === 0 &&
          view.detailTitle === 'shop/shop-1' &&
          row?.text.includes('approved') &&
          !view.detailButtons.includes('Approve…')
          ? view
          : false;
      },
      READ_BOUND,
      'shop/shop-1 read back as approved',
    );
    say(
      'after Check status, shop/shop-1 shows approved in detail & queue with no Approve… button and 1 conditional PATCH',
      fixture.patches.length === 1 &&
        fixture.patches[0].path ===
          '/apis/apprafter.io/v1alpha1/namespaces/shop/migrationplans/shop-1/status' &&
        fixture.patches[0].status === 200 &&
        fixture.patches[0].body?.status?.phase === 'approved' &&
        fixture.patches[0].body?.metadata?.uid === 'uid-app-1' &&
        fixture.patches[0].body?.metadata?.resourceVersion === '101' &&
        shopAfter.detailText.includes('approved'),
      JSON.stringify(fixture.patches[0]),
    );
    await app.captureTo(path.join(evidence, '02-approved-shop-1.png')).catch(() => {});

    // Stage B — apprafter-system/app-in-system: application scope inside apprafter-system => NO Reject… + ADR 0027
    const appInSys = await selectQueuePlan(app, ui, 'apprafter-system/app-in-system', [
      'ConfigRemove',
    ]);
    say(
      'apprafter-system/app-in-system hides Reject… despite namespace and quotes ADR 0027 verbatim with 0 new PATCHes',
      appInSys.detailButtons.includes('Approve…') &&
        !appInSys.detailButtons.includes('Reject…') &&
        appInSys.detailCallouts.some((c) => c.includes(APPLICATION_REJECT_RULE)) &&
        fixture.patches.length === 1,
      JSON.stringify(appInSys.detailButtons),
    );

    // Stage C — other/shop-1: equal name SourceCredential => isolated detail, NO Reject… + ADR 0039
    const scView = await selectQueuePlan(app, ui, 'other/shop-1', ['github-deploy-key']);
    say(
      'other/shop-1 (equal name) shows sourcecredential github-deploy-key, hides Reject…, quotes ADR 0039 verbatim with 0 new PATCHes',
      scView.detailButtons.includes('Approve…') &&
        !scView.detailButtons.includes('Reject…') &&
        scView.detailText.includes('sourcecredential') &&
        !scView.detailText.includes('DatabaseColumnDrop') &&
        scView.detailCallouts.some((c) => c.includes(SOURCECREDENTIAL_REJECT_RULE)) &&
        fixture.patches.length === 1,
      JSON.stringify({ title: scView.detailTitle, buttons: scView.detailButtons }),
    );

    // Stage D — apprafter-system/platform-upgrade: platform scope => Reject… works via OS gesture
    const platView = await selectQueuePlan(app, ui, 'apprafter-system/platform-upgrade', [
      'cilium',
      'argocd',
    ]);
    say(
      'apprafter-system/platform-upgrade shows both Approve… and Reject… with platform components',
      platView.detailButtons.includes('Approve…') &&
        platView.detailButtons.includes('Reject…') &&
        platView.detailCode.includes('cilium') &&
        platView.detailCode.includes('argocd'),
      JSON.stringify(platView.detailButtons),
    );

    await ui.clickButton(/^Reject…$/, 'Reject platform-upgrade', { timeoutMs: READ_BOUND });
    const rejectConfirm = await confirmPlan(app, ui, {
      confirmLabel: 'Reject plan',
      password: PASSWORD,
      timeoutMs: DIALOG_BOUND,
    });
    say(
      'reject ConfirmDialog required OS confirmation field and carried platform-upgrade identity',
      rejectConfirm.dialog === true &&
        rejectConfirm.passwordTyped === true &&
        rejectConfirm.previewText.includes('apprafter-system/platform-upgrade'),
      JSON.stringify({ dialog: rejectConfirm.dialog, passwordTyped: rejectConfirm.passwordTyped }),
    );

    const rejectReceipt = await waitFor(
      async () => {
        const view = await probeApprovals(ui);
        return (
          view.dialogs.find(
            (d) => d.includes('Rejection recorded') || d.includes('status.phase = rejected'),
          ) ?? false
        );
      },
      DIALOG_BOUND,
      'rejection recorded receipt dialog',
    );
    say(
      'reject receipt confirms status.phase = rejected recorded',
      true,
      rejectReceipt.slice(0, 220),
    );
    await ui.clickButton(/^Check status$/, 'Check status after reject', {
      scope: 'dialog',
      timeoutMs: DIALOG_BOUND,
    });

    const platAfter = await waitFor(
      async () => {
        const view = await probeApprovals(ui);
        const row = view.queueItems.find((i) => i.label === 'apprafter-system/platform-upgrade');
        return view.dialogs.length === 0 &&
          view.detailTitle === 'apprafter-system/platform-upgrade' &&
          row?.text.includes('rejected') &&
          !view.detailButtons.includes('Approve…') &&
          !view.detailButtons.includes('Reject…')
          ? view
          : false;
      },
      READ_BOUND,
      'platform-upgrade read back as rejected',
    );
    say(
      'after Check status, platform-upgrade shows rejected with no action buttons and 2nd conditional PATCH',
      fixture.patches.length === 2 &&
        fixture.patches[1].path ===
          '/apis/apprafter.io/v1alpha1/namespaces/apprafter-system/migrationplans/platform-upgrade/status' &&
        fixture.patches[1].status === 200 &&
        fixture.patches[1].body?.status?.phase === 'rejected' &&
        fixture.patches[1].body?.metadata?.uid === 'uid-plat-1' &&
        fixture.patches[1].body?.metadata?.resourceVersion === '201' &&
        platAfter.detailText.includes('rejected'),
      JSON.stringify(fixture.patches[1]),
    );
    await app.captureTo(path.join(evidence, '03-rejected-platform.png')).catch(() => {});

    // Stage E — apprafter-system/platform-denied: 403 Forbidden refusal with zero retries
    await selectQueuePlan(app, ui, 'apprafter-system/platform-denied', ['PolicyChange']);
    await ui.clickButton(/^Reject…$/, 'Reject platform-denied', { timeoutMs: READ_BOUND });
    const deniedConfirm = await confirmPlan(app, ui, {
      confirmLabel: 'Reject plan',
      password: PASSWORD,
      timeoutMs: DIALOG_BOUND,
    });
    say(
      'denied platform reject ConfirmDialog required OS confirmation',
      deniedConfirm.dialog === true && deniedConfirm.passwordTyped === true,
      JSON.stringify({ dialog: deniedConfirm.dialog, passwordTyped: deniedConfirm.passwordTyped }),
    );

    const deniedReceipt = await waitFor(
      async () => {
        const view = await probeApprovals(ui);
        return (
          view.dialogs.find(
            (d) => d.includes('denied (forbidden)') && d.includes('Nothing was patched'),
          ) ?? false
        );
      },
      DIALOG_BOUND,
      '403 forbidden rejection receipt dialog',
    );
    say(
      '403 refusal surfaces forbidden denial and zero-retry honesty',
      true,
      deniedReceipt.slice(0, 240),
    );
    await app.captureTo(path.join(evidence, '04-denied-platform-403.png')).catch(() => {});

    await ui.clickButton(/^Check status$/, 'Check status after 403 denial', {
      scope: 'dialog',
      timeoutMs: DIALOG_BOUND,
    });
    const deniedAfter = await waitFor(
      async () => {
        const view = await probeApprovals(ui);
        const row = view.queueItems.find((i) => i.label === 'apprafter-system/platform-denied');
        return view.dialogs.length === 0 &&
          view.detailTitle === 'apprafter-system/platform-denied' &&
          row?.text.includes('pending-approval') &&
          view.detailButtons.includes('Reject…')
          ? view
          : false;
      },
      READ_BOUND,
      'platform-denied remains pending-approval after 403',
    );
    say(
      'after 403 refusal, platform-denied stays pending-approval with single 403 PATCH attempt (no retry)',
      fixture.patches.length === 3 &&
        fixture.patches[2].path ===
          '/apis/apprafter.io/v1alpha1/namespaces/apprafter-system/migrationplans/platform-denied/status' &&
        fixture.patches[2].status === 403 &&
        deniedAfter.detailButtons.includes('Reject…'),
      JSON.stringify(fixture.patches[2]),
    );

    results.patches = fixture.patches;
    results.discoveryHit = fixture.PROOF.filter((p) => fixture.routes.some((r) => r.path === p));
    exitCode = assertions.every((a) => a.ok) ? 0 : 1;
  } catch (err) {
    console.error(`journey error: ${err?.stack ?? err}`);
    results.error = String(err?.stack ?? err);
    exitCode = 1;
  } finally {
    if (app) {
      try {
        const { sessionDeleted } = await app.close();
        exits.appSessionDelete = sessionDeleted === true;
      } catch (cause) {
        exits.appSessionDelete = `error: ${cause.message}`;
      }
    }
    if (group) {
      try {
        await stopGroup(group);
        exits.driverGroupStop = 'stopped';
      } catch (cause) {
        exits.driverGroupStop = `error: ${cause.message}`;
      }
    }
    if (app) {
      try {
        await waitFor(
          async () => {
            try {
              process.kill(app.pid, 0);
              return false;
            } catch (cause) {
              if (cause.code === 'ESRCH') return true;
              throw cause;
            }
          },
          20_000,
          `app pid ${app.pid} gone after cleanup`,
        );
        exits.appPidGone = true;
      } catch {
        exits.appPidGone = false;
      }
    }
    if (fixture) {
      await fixture.close().catch(() => {});
      exits.fixtureClose = 'closed';
    }
    fs.rmSync(busDir, { recursive: true, force: true });
    exits.busDirGone = !fs.existsSync(busDir);
    fs.writeFileSync(resultPath, `${JSON.stringify(results, null, 2)}\n`, { mode: 0o600 });
    const passed = assertions.filter((a) => a.ok).length;
    console.log(
      `d7-approvals journey ${exitCode === 0 ? 'PASSED' : 'FAILED'}: ${passed}/${assertions.length}, exit ${exitCode}`,
    );
    console.log(`exits: ${JSON.stringify(exits)}`);
    console.log(`evidence: ${evidence}`);
  }
  process.exit(exitCode);
}

main();
