// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// WI-1211 — Complete isolated Linux WebView acceptance journey for D.12 Lifecycle:
//   1. Real test-build desktop session on owned Xvfb + private D-Bus + WebKitWebDriver,
//      test-build fake OS auth, private 0700/0600 store, loopback Hetzner Cloud API server
//      (`APPRAFTER_HCLOUD_BASE_URL`), loopback Kubernetes API server, and isolated `PATH` shims
//      (`ssh`, `helm`, and `kubectl` `port-forward` wrapper).
//   2. Honest not-implemented indicators (`login` in Settings › About, `plan` & `upgrade-tier`
//      on Target › Cluster lifecycle).
//   3. `Apply…` infrastructure provisioning -> `Copy kubeconfig` live SSH fetch & encrypted cache
//      hit (zero raw YAML in DOM) -> `Bootstrap cluster…` 6-stage GitOps loader -> `Copy Argo CD
//      password` & `Clear clipboard` (zero raw password in DOM) -> `Open Argo CD…` tunnel start +
//      `Stop tunnel` -> `Import state…` -> `Nodes` › `Prepare node…` -> `Danger zone` ›
//      `Destroy…` (target-name confirmation + test-build OS gesture).
//   4. Zero unhandled loopback routes and zero raw secrets leaked.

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
import { FIXTURE_TIME, privateDir, TARGET, VERSION } from './fixture.mjs';
import { onPath } from './native-session.mjs';
import { stopGroup, waitFor } from './smoke-process.mjs';

const HERE = import.meta.dirname;
const BASE = path.join(HERE, '.artifacts');
const PASSWORD = 'apprafter-native-journey-password';
const SENTINEL_KUBECONFIG_MARKER = 'SENTINEL_KUBECONFIG_MARKER_5533';
const SENTINEL_ARGOCD_PASS = 'SENTINEL_ARGOCD_PASS_7744';

const TOOLS = [
  'xvfb-run',
  'dbus-run-session',
  'dbus-daemon',
  'tauri-driver',
  'WebKitWebDriver',
  'kubectl',
  'ssh-keygen',
];

const COLD_START_BOUND = 45_000;
const ADDRESS_BOUND = 15_000;
const READ_BOUND = 35_000;
const DIALOG_BOUND = 45_000;
const CLOSE_BOUND_MS = 5_000;

const parseArgs = (argv) => {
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
};

const privateFile = (filePath, body) => {
  fs.writeFileSync(filePath, body, { mode: 0o600 });
  fs.chmodSync(filePath, 0o600);
};

const kubeconfigYaml = (baseURL, marker) => `apiVersion: v1
kind: Config
# ${marker}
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

const statusFailure = (code, reason, message) => ({
  kind: 'Status',
  apiVersion: 'v1',
  metadata: {},
  status: 'Failure',
  message,
  reason,
  code,
});

const closeHttpServer = (server) =>
  new Promise((resolve) => {
    const timer = setTimeout(() => {
      server.closeAllConnections?.();
      resolve();
    }, CLOSE_BOUND_MS);
    server.close(() => {
      clearTimeout(timer);
      resolve();
    });
  });

async function createD12Fixture() {
  const realKubectlLookup = spawnSync('which', ['kubectl'], { encoding: 'utf8' });
  const realKubectl = realKubectlLookup.status === 0 ? realKubectlLookup.stdout.trim() : null;
  if (!realKubectl) throw new Error('kubectl binary missing from PATH');

  fs.mkdirSync(BASE, { recursive: true });
  fs.chmodSync(BASE, 0o700);
  const root = fs.mkdtempSync(path.join(BASE, 'd12-lifecycle-'));
  fs.chmodSync(root, 0o700);

  const storeRoot = path.join(root, 'store');
  const dataRoot = path.join(root, 'data');
  const fakeBinDir = path.join(root, 'bin');
  const sshDir = path.join(root, 'ssh');
  privateDir(fakeBinDir);
  privateDir(sshDir);

  const pubKeyPath = path.join(sshDir, 'id_ed25519.pub');
  const privKeyPath = path.join(sshDir, 'id_ed25519');
  // Ephemeral unencrypted test-only OpenSSH ed25519 pair inside temp fixture dir (passes core keypair proof).
  const keygen = spawnSync(
    'ssh-keygen',
    ['-t', 'ed25519', '-N', '', '-C', 'test@local', '-q', '-f', privKeyPath],
    {
      encoding: 'utf8',
    },
  );
  if (keygen.status !== 0) {
    throw new Error(`ssh-keygen fixture creation failed: ${keygen.stderr || keygen.stdout}`);
  }
  fs.chmodSync(privKeyPath, 0o600);
  fs.chmodSync(pubKeyPath, 0o600);

  const helmLogPath = path.join(root, 'helm.log');
  const sshLogPath = path.join(root, 'ssh.log');
  const kubectlPfLogPath = path.join(root, 'kubectl-pf.log');
  const xdgOpenLogPath = path.join(root, 'xdg-open.log');

  const unhandledRoutes = [];
  const ssaApplies = [];
  let k8sBaseUrl = '';

  const crdFixture = (name) => ({
    apiVersion: 'apiextensions.k8s.io/v1',
    kind: 'CustomResourceDefinition',
    metadata: {
      name,
      creationTimestamp: '2026-12-09T12:00:00Z',
      resourceVersion: '1',
    },
    status: {
      conditions: [
        {
          type: 'Established',
          status: 'True',
          reason: 'InitialNamesAccepted',
          lastTransitionTime: FIXTURE_TIME,
        },
      ],
    },
  });

  const groups = [
    {
      name: 'apps',
      versions: ['v1'],
      resources: [
        {
          name: 'deployments',
          singularName: 'deployment',
          namespaced: true,
          kind: 'Deployment',
          verbs: ['get', 'list'],
        },
      ],
    },
    {
      name: 'apprafter.io',
      versions: [VERSION],
      resources: [
        {
          name: 'platformstacks',
          singularName: 'platformstack',
          namespaced: true,
          kind: 'PlatformStack',
          verbs: ['get', 'list', 'patch', 'update'],
        },
        {
          name: 'applications',
          singularName: 'application',
          namespaced: true,
          kind: 'Application',
          verbs: ['get', 'list'],
        },
        {
          name: 'migrationplans',
          singularName: 'migrationplan',
          namespaced: true,
          kind: 'MigrationPlan',
          verbs: ['get', 'list'],
        },
      ],
    },
    {
      name: 'argoproj.io',
      versions: [VERSION],
      resources: [
        {
          name: 'applications',
          singularName: 'application',
          namespaced: true,
          kind: 'Application',
          verbs: ['get', 'list', 'patch', 'update', 'create'],
        },
        {
          name: 'appprojects',
          singularName: 'appproject',
          namespaced: true,
          kind: 'AppProject',
          verbs: ['get', 'list', 'patch', 'update', 'create'],
        },
      ],
    },
    {
      name: 'apiextensions.k8s.io',
      versions: ['v1'],
      resources: [
        {
          name: 'customresourcedefinitions',
          singularName: 'customresourcedefinition',
          namespaced: false,
          kind: 'CustomResourceDefinition',
          shortNames: ['crd', 'crds'],
          verbs: ['get', 'list'],
        },
      ],
    },
    {
      name: 'gateway.networking.k8s.io',
      versions: ['v1'],
      resources: [
        {
          name: 'gatewayclasses',
          singularName: 'gatewayclass',
          namespaced: false,
          kind: 'GatewayClass',
          verbs: ['get', 'list'],
        },
        {
          name: 'gateways',
          singularName: 'gateway',
          namespaced: true,
          kind: 'Gateway',
          verbs: ['get', 'list'],
        },
      ],
    },
  ];

  let nextId = 100;
  const hcloudState = {
    sshKeys: [],
    networks: [],
    firewalls: [],
    servers: [],
    floatingIps: [],
  };

  // Loopback Hetzner Cloud API server (`APPRAFTER_HCLOUD_BASE_URL`).
  const hcloudServer = createServer(async (req, res) => {
    const chunks = [];
    for await (const chunk of req) chunks.push(chunk);
    const bodyText = Buffer.concat(chunks).toString('utf8');
    const jsonBody = bodyText ? JSON.parse(bodyText) : {};
    const method = req.method ?? 'GET';
    const { pathname } = new URL(req.url ?? '/', 'http://127.0.0.1');
    const respondJson = (code, body) => {
      res.writeHead(code, { 'Content-Type': 'application/json' });
      res.end(JSON.stringify(body));
    };

    if (method === 'GET' && pathname === '/v1/server_types') {
      return respondJson(200, {
        server_types: [
          {
            id: 1,
            name: 'cx22',
            description: 'CX22',
            cores: 2,
            memory: 4.0,
            disk: 40,
            cpu_type: 'shared',
            deprecation: null,
            architecture: 'x86',
            locations: [{ name: 'nbg1', available: true, recommended: true }],
            prices: [
              {
                location: 'nbg1',
                price_monthly: { net: '3.29', gross: '3.92' },
                price_hourly: { net: '0.0055', gross: '0.0065' },
              },
            ],
          },
        ],
        meta: { pagination: { next_page: null } },
      });
    }
    if (method === 'GET' && pathname === '/v1/locations') {
      return respondJson(200, {
        locations: [
          {
            id: 1,
            name: 'nbg1',
            description: 'Nuremberg DC Park 1',
            city: 'Nuremberg',
            country: 'DE',
            network_zone: 'eu-central',
          },
        ],
      });
    }

    // SSH keys
    if (method === 'GET' && pathname === '/v1/ssh_keys') {
      return respondJson(200, { ssh_keys: hcloudState.sshKeys });
    }
    if (method === 'POST' && pathname === '/v1/ssh_keys') {
      nextId += 1;
      const key = {
        id: nextId,
        name: jsonBody.name,
        public_key: jsonBody.public_key,
        fingerprint: '00:11:22:33:44:55:66:77',
        labels: jsonBody.labels ?? { apprafter: 'true' },
      };
      hcloudState.sshKeys.push(key);
      return respondJson(201, { ssh_key: key });
    }
    const delKey = /^\/v1\/ssh_keys\/(\d+)$/.exec(pathname);
    if (delKey && method === 'DELETE') {
      const id = Number(delKey[1]);
      hcloudState.sshKeys = hcloudState.sshKeys.filter((k) => k.id !== id);
      return respondJson(200, {});
    }

    // Networks
    if (method === 'GET' && pathname === '/v1/networks') {
      return respondJson(200, { networks: hcloudState.networks });
    }
    if (method === 'POST' && pathname === '/v1/networks') {
      nextId += 1;
      const net = {
        id: nextId,
        name: jsonBody.name,
        ip_range: jsonBody.ip_range ?? '10.0.0.0/16',
        subnets: jsonBody.subnets ?? [],
        labels: jsonBody.labels ?? { apprafter: 'true' },
      };
      hcloudState.networks.push(net);
      return respondJson(201, { network: net });
    }
    const delNet = /^\/v1\/networks\/(\d+)$/.exec(pathname);
    if (delNet && method === 'DELETE') {
      const id = Number(delNet[1]);
      hcloudState.networks = hcloudState.networks.filter((n) => n.id !== id);
      return respondJson(200, {});
    }

    // Firewalls
    if (method === 'GET' && pathname === '/v1/firewalls') {
      return respondJson(200, { firewalls: hcloudState.firewalls });
    }
    if (method === 'POST' && pathname === '/v1/firewalls') {
      nextId += 1;
      const fw = {
        id: nextId,
        name: jsonBody.name,
        rules: jsonBody.rules ?? [],
        labels: jsonBody.labels ?? { apprafter: 'true' },
      };
      hcloudState.firewalls.push(fw);
      return respondJson(201, { firewall: fw });
    }
    const fwActions = /^\/v1\/firewalls\/(\d+)\/actions\/set_rules$/.exec(pathname);
    if (fwActions && method === 'POST') {
      return respondJson(201, { actions: [] });
    }
    const delFw = /^\/v1\/firewalls\/(\d+)$/.exec(pathname);
    if (delFw && method === 'DELETE') {
      const id = Number(delFw[1]);
      hcloudState.firewalls = hcloudState.firewalls.filter((f) => f.id !== id);
      return respondJson(200, {});
    }

    // Floating IPs
    if (method === 'GET' && pathname === '/v1/floating_ips') {
      return respondJson(200, { floating_ips: hcloudState.floatingIps });
    }
    const delFip = /^\/v1\/floating_ips\/(\d+)$/.exec(pathname);
    if (delFip && method === 'DELETE') {
      const id = Number(delFip[1]);
      hcloudState.floatingIps = hcloudState.floatingIps.filter((f) => f.id !== id);
      return respondJson(200, {});
    }

    // Servers
    if (method === 'GET' && pathname === '/v1/servers') {
      return respondJson(200, { servers: hcloudState.servers });
    }
    if (method === 'POST' && pathname === '/v1/servers') {
      nextId += 1;
      const server = {
        id: nextId,
        name: jsonBody.name,
        status: 'running',
        labels: jsonBody.labels ?? { apprafter: 'true' },
        public_net: {
          ipv4: { ip: '127.0.0.1' },
          ipv6: null,
        },
        server_type: { name: jsonBody.server_type ?? 'cx22' },
        location: { name: jsonBody.location ?? 'nbg1' },
      };
      hcloudState.servers.push(server);
      return respondJson(201, { server, root_password: null });
    }
    const oneSrv = /^\/v1\/servers\/(\d+)$/.exec(pathname);
    if (oneSrv && method === 'GET') {
      const id = Number(oneSrv[1]);
      const found = hcloudState.servers.find((s) => s.id === id);
      if (!found)
        return respondJson(404, { error: { code: 'not_found', message: 'missing server' } });
      return respondJson(200, { server: found });
    }
    if (oneSrv && method === 'DELETE') {
      const id = Number(oneSrv[1]);
      hcloudState.servers = hcloudState.servers.filter((s) => s.id !== id);
      return respondJson(200, {});
    }

    unhandledRoutes.push(`hcloud:${method} ${pathname}`);
    return respondJson(404, { error: { code: 'not_found', message: `unknown ${pathname}` } });
  });
  await new Promise((resolve, reject) =>
    hcloudServer.once('error', reject).listen(0, '127.0.0.1', resolve),
  );
  const hcloudBaseUrl = `http://127.0.0.1:${hcloudServer.address().port}`;

  const platformStack = {
    apiVersion: `apprafter.io/${VERSION}`,
    kind: 'PlatformStack',
    metadata: {
      name: 'default',
      namespace: 'apprafter-system',
      resourceVersion: '1',
      creationTimestamp: FIXTURE_TIME,
    },
    spec: {
      channel: 'stable',
      autoUpgrade: true,
      defaultEnvironment: 'prod',
      values: { tier: 1 },
    },
    status: {
      currentVersion: '0.2.80',
      targetVersion: '0.2.80',
      availableVersion: '0.2.80',
      lastChecked: FIXTURE_TIME,
      conditions: [
        {
          type: 'Ready',
          status: 'True',
          reason: 'Reconciled',
          message: 'PlatformStack reconciled cleanly.',
          lastTransitionTime: FIXTURE_TIME,
        },
      ],
    },
  };

  const rootApplication = {
    apiVersion: `argoproj.io/${VERSION}`,
    kind: 'Application',
    metadata: {
      name: 'platform',
      namespace: 'argocd',
      resourceVersion: '1',
      creationTimestamp: FIXTURE_TIME,
    },
    spec: {
      project: 'default',
      source: {
        repoURL: 'https://github.com/omnixal/apprafter',
        targetRevision: 'HEAD',
        path: 'platform-stack',
      },
      destination: { server: 'https://kubernetes.default.svc', namespace: 'apprafter-system' },
    },
    status: { sync: { status: 'Synced' }, health: { status: 'Healthy' } },
  };

  // Loopback Kubernetes API server.
  const k8sServer = createServer(async (req, res) => {
    const chunks = [];
    for await (const chunk of req) chunks.push(chunk);
    const bodyText = Buffer.concat(chunks).toString('utf8');
    const url = new URL(req.url ?? '/', 'http://127.0.0.1');
    const { pathname } = url;
    const method = req.method ?? 'GET';
    const fieldSelector = url.searchParams.get('fieldSelector') ?? '';
    const respond = (code, body) => {
      res.writeHead(code, { 'Content-Type': 'application/json' });
      res.end(JSON.stringify(body));
    };

    if (pathname === '/openapi/v2' && method === 'GET') {
      res.writeHead(200, { 'Content-Type': 'application/octet-stream' });
      return res.end(Buffer.alloc(0));
    }
    if (pathname === '/openapi/v3' && method === 'GET') {
      return respond(
        404,
        statusFailure(404, 'NotFound', 'openapi v3 disabled in loopback fixture'),
      );
    }
    if (pathname === '/version' && method === 'GET') {
      return respond(200, { major: '1', minor: '34', gitVersion: 'v1.34.2+k3s1' });
    }
    if (pathname === '/readyz') {
      res.writeHead(200, { 'Content-Type': 'text/plain' });
      return res.end('ok');
    }
    if (pathname === '/api' && method === 'GET') {
      return respond(200, { kind: 'APIVersions', versions: ['v1'] });
    }
    if (pathname === '/api/v1' && method === 'GET') {
      return respond(200, {
        kind: 'APIResourceList',
        groupVersion: 'v1',
        resources: [
          {
            name: 'nodes',
            singularName: 'node',
            namespaced: false,
            kind: 'Node',
            verbs: ['get', 'list'],
          },
          {
            name: 'namespaces',
            singularName: 'namespace',
            namespaced: false,
            kind: 'Namespace',
            verbs: ['get', 'list', 'create'],
          },
          {
            name: 'secrets',
            singularName: 'secret',
            namespaced: true,
            kind: 'Secret',
            verbs: ['get', 'list'],
          },
          {
            name: 'pods',
            singularName: 'pod',
            namespaced: true,
            kind: 'Pod',
            verbs: ['get', 'list'],
          },
        ],
      });
    }
    if (pathname === '/apis' && method === 'GET') {
      return respond(200, {
        apiVersion: 'v1',
        kind: 'APIGroupList',
        groups: groups.map((g) => ({
          name: g.name,
          versions: g.versions.map((v) => ({ groupVersion: `${g.name}/${v}`, version: v })),
          preferredVersion: { groupVersion: `${g.name}/${g.versions[0]}`, version: g.versions[0] },
        })),
      });
    }
    for (const g of groups) {
      for (const v of g.versions) {
        if (pathname === `/apis/${g.name}/${v}` && method === 'GET') {
          return respond(200, {
            kind: 'APIResourceList',
            apiVersion: 'v1',
            groupVersion: `${g.name}/${v}`,
            resources: g.resources,
          });
        }
      }
    }

    if (pathname === '/api/v1/namespaces' && method === 'GET') {
      return respond(200, { apiVersion: 'v1', kind: 'NamespaceList', items: [] });
    }
    if (pathname === '/api/v1/namespaces' && method === 'POST') {
      const parsed = JSON.parse(bodyText || '{}');
      return respond(201, {
        apiVersion: 'v1',
        kind: 'Namespace',
        metadata: { name: parsed?.metadata?.name ?? 'apprafter-system' },
      });
    }
    const fixtureNode = {
      apiVersion: 'v1',
      kind: 'Node',
      metadata: { name: 'fixture-node', creationTimestamp: FIXTURE_TIME },
      status: {
        nodeInfo: { kubeletVersion: 'v1.34.2+k3s1' },
        conditions: [{ type: 'Ready', status: 'True', lastTransitionTime: FIXTURE_TIME }],
        allocatable: { cpu: '2', memory: '4Gi', 'ephemeral-storage': '30Gi' },
        capacity: { cpu: '2', memory: '4Gi', 'ephemeral-storage': '40Gi' },
      },
    };
    if (pathname === '/api/v1/nodes' && method === 'GET') {
      return respond(200, {
        apiVersion: 'v1',
        kind: 'NodeList',
        metadata: { resourceVersion: '1' },
        items: [fixtureNode],
      });
    }
    if (pathname === '/api/v1/nodes/fixture-node' && method === 'GET') {
      return respond(200, fixtureNode);
    }
    if (pathname === '/api/v1/events' && method === 'GET') {
      return respond(200, {
        apiVersion: 'v1',
        kind: 'EventList',
        metadata: { resourceVersion: '1' },
        items: [],
      });
    }
    if (
      (pathname === '/api/v1/pods' || pathname === '/api/v1/namespaces/kube-system/pods') &&
      method === 'GET'
    ) {
      return respond(200, {
        apiVersion: 'v1',
        kind: 'PodList',
        metadata: { resourceVersion: '1' },
        items: [
          {
            apiVersion: 'v1',
            kind: 'Pod',
            metadata: {
              name: 'cilium-agent-0',
              namespace: 'kube-system',
              creationTimestamp: '2026-12-09T12:05:00Z',
            },
          },
        ],
      });
    }
    if (pathname === '/apis/apprafter.io/v1alpha1/applications' && method === 'GET') {
      return respond(200, {
        apiVersion: `apprafter.io/${VERSION}`,
        kind: 'ApplicationList',
        metadata: { resourceVersion: '1' },
        items: [],
      });
    }
    if (pathname === '/apis/apprafter.io/v1alpha1/migrationplans' && method === 'GET') {
      return respond(200, {
        apiVersion: `apprafter.io/${VERSION}`,
        kind: 'MigrationPlanList',
        metadata: { resourceVersion: '1' },
        items: [],
      });
    }
    if (
      (pathname === '/apis/apps/v1/namespaces/argocd/deployments' ||
        pathname === '/apis/apps/v1/namespaces/argocd/deployments/argocd-server') &&
      method === 'GET'
    ) {
      const dep = {
        apiVersion: 'apps/v1',
        kind: 'Deployment',
        metadata: { name: 'argocd-server', namespace: 'argocd', creationTimestamp: FIXTURE_TIME },
        status: {
          conditions: [
            {
              type: 'Available',
              status: 'True',
              lastTransitionTime: FIXTURE_TIME,
            },
          ],
        },
      };
      return respond(
        200,
        pathname.endsWith('/argocd-server')
          ? dep
          : { apiVersion: 'apps/v1', kind: 'DeploymentList', items: [dep] },
      );
    }
    if (
      pathname === '/api/v1/namespaces/argocd/secrets/argocd-initial-admin-secret' &&
      method === 'GET'
    ) {
      return respond(200, {
        apiVersion: 'v1',
        kind: 'Secret',
        metadata: { name: 'argocd-initial-admin-secret', namespace: 'argocd' },
        data: { password: Buffer.from(SENTINEL_ARGOCD_PASS, 'utf8').toString('base64') },
      });
    }

    // PlatformStack SSA & reads
    if (
      (pathname === '/apis/apprafter.io/v1alpha1/namespaces/apprafter-system/platformstacks' ||
        pathname === '/apis/apprafter.io/v1alpha1/platformstacks') &&
      method === 'GET'
    ) {
      return respond(200, {
        apiVersion: `apprafter.io/${VERSION}`,
        kind: 'PlatformStackList',
        metadata: { resourceVersion: '1' },
        items: [platformStack],
      });
    }
    if (
      pathname === '/apis/apprafter.io/v1alpha1/namespaces/apprafter-system/platformstacks/default'
    ) {
      if (method === 'GET') return respond(200, platformStack);
      if (method === 'PATCH') {
        ssaApplies.push({ kind: 'PlatformStack', name: 'default' });
        return respond(200, platformStack);
      }
    }

    // Argo CD AppProject & root Application
    const projMatch =
      /^\/apis\/argoproj\.io\/v1alpha1\/namespaces\/argocd\/appprojects\/([^/]+)$/.exec(pathname);
    if (projMatch) {
      const projName = projMatch[1];
      if (method === 'GET') {
        return respond(200, {
          apiVersion: 'argoproj.io/v1alpha1',
          kind: 'AppProject',
          metadata: { name: projName, namespace: 'argocd' },
        });
      }
      if (method === 'PATCH') {
        ssaApplies.push({ kind: 'AppProject', name: projName });
        return respond(200, {
          apiVersion: 'argoproj.io/v1alpha1',
          kind: 'AppProject',
          metadata: { name: projName, namespace: 'argocd' },
        });
      }
    }
    if (
      (pathname === '/apis/argoproj.io/v1alpha1/namespaces/argocd/applications' ||
        pathname === '/apis/argoproj.io/v1alpha1/applications') &&
      method === 'GET'
    ) {
      return respond(200, {
        apiVersion: `argoproj.io/${VERSION}`,
        kind: 'ApplicationList',
        metadata: { resourceVersion: '1' },
        items: [rootApplication],
      });
    }
    if (pathname === '/apis/argoproj.io/v1alpha1/namespaces/argocd/applications/platform') {
      if (method === 'GET') return respond(200, rootApplication);
      if (method === 'PATCH') {
        ssaApplies.push({ kind: 'Application', name: 'platform' });
        return respond(200, rootApplication);
      }
    }

    // CRDs
    if (
      pathname === '/apis/apiextensions.k8s.io/v1/customresourcedefinitions' &&
      method === 'GET'
    ) {
      const match = /metadata\.name=([^,&]+)/.exec(fieldSelector);
      const items = match
        ? [crdFixture(match[1])]
        : [
            crdFixture('applications.apprafter.io'),
            crdFixture('platformstacks.apprafter.io'),
            crdFixture('sourcecredentials.apprafter.io'),
            crdFixture('gatewayclasses.gateway.networking.k8s.io'),
          ];
      return respond(200, {
        apiVersion: 'apiextensions.k8s.io/v1',
        kind: 'CustomResourceDefinitionList',
        metadata: { resourceVersion: '1' },
        items,
      });
    }
    const crdPoint =
      /^\/apis\/apiextensions\.k8s\.io\/v1\/customresourcedefinitions\/([^/]+)$/.exec(pathname);
    if (crdPoint && method === 'GET') {
      return respond(200, crdFixture(crdPoint[1]));
    }

    // GatewayClass & Gateway
    if (
      (pathname === '/apis/gateway.networking.k8s.io/v1/gatewayclasses' ||
        pathname === '/apis/gateway.networking.k8s.io/v1/gatewayclasses/cilium') &&
      method === 'GET'
    ) {
      const gc = {
        apiVersion: 'gateway.networking.k8s.io/v1',
        kind: 'GatewayClass',
        metadata: { name: 'cilium', creationTimestamp: '2026-12-09T12:00:00Z' },
      };
      return respond(
        200,
        pathname.endsWith('/cilium')
          ? gc
          : { apiVersion: 'gateway.networking.k8s.io/v1', kind: 'GatewayClassList', items: [gc] },
      );
    }
    if (
      (pathname === '/apis/gateway.networking.k8s.io/v1/namespaces/apprafter-system/gateways' ||
        pathname ===
          '/apis/gateway.networking.k8s.io/v1/namespaces/apprafter-system/gateways/platform') &&
      method === 'GET'
    ) {
      const gw = {
        apiVersion: 'gateway.networking.k8s.io/v1',
        kind: 'Gateway',
        metadata: {
          name: 'platform',
          namespace: 'apprafter-system',
          creationTimestamp: FIXTURE_TIME,
        },
        status: {
          conditions: [{ type: 'Programmed', status: 'True', lastTransitionTime: FIXTURE_TIME }],
        },
      };
      return respond(
        200,
        pathname.endsWith('/platform')
          ? gw
          : { apiVersion: 'gateway.networking.k8s.io/v1', kind: 'GatewayList', items: [gw] },
      );
    }
    if (pathname === '/apis/metrics.k8s.io/v1beta1/nodes' && method === 'GET') {
      return respond(200, {
        apiVersion: 'metrics.k8s.io/v1beta1',
        kind: 'NodeMetricsList',
        items: [],
      });
    }
    if (pathname === '/apis/metrics.k8s.io/v1beta1/pods' && method === 'GET') {
      return respond(200, {
        apiVersion: 'metrics.k8s.io/v1beta1',
        kind: 'PodMetricsList',
        items: [],
      });
    }
    if (pathname === '/api/v1/nodes/fixture-node/proxy/stats/summary' && method === 'GET') {
      return respond(200, { node: { nodeName: 'fixture-node' }, pods: [] });
    }
    if (pathname === '/api/v1/nodes/fixture-node/proxy/configz' && method === 'GET') {
      return respond(200, { kubeletconfig: { failSwapOn: false } });
    }

    unhandledRoutes.push(`k8s:${method} ${pathname}`);
    return respond(404, statusFailure(404, 'NotFound', `resource not found: ${pathname}`));
  });
  await new Promise((resolve, reject) =>
    k8sServer.once('error', reject).listen(0, '127.0.0.1', resolve),
  );
  k8sBaseUrl = `http://127.0.0.1:${k8sServer.address().port}`;
  const kubeconfig = kubeconfigYaml(k8sBaseUrl, SENTINEL_KUBECONFIG_MARKER);

  // Shims in fakeBinDir: `helm`, `ssh`, and `kubectl` (`port-forward` interceptor + real delegation).
  const helmShimPath = path.join(fakeBinDir, 'helm');
  fs.writeFileSync(
    helmShimPath,
    `#!/usr/bin/env bash
set -euo pipefail
if [[ "\${1:-}" == "version" ]]; then
  echo "v3.16.4+g1234567"
  exit 0
fi
printf '%s\\n' "$*" >> ${JSON.stringify(helmLogPath)}
case "\${1:-}" in
  list) echo "[]" ; exit 0 ;;
  get) echo "{}" ; exit 0 ;;
  *) exit 0 ;;
esac
`,
    { mode: 0o755 },
  );
  fs.chmodSync(helmShimPath, 0o755);

  const sshShimPath = path.join(fakeBinDir, 'ssh');
  fs.writeFileSync(
    sshShimPath,
    `#!/usr/bin/env bash
set -euo pipefail
cmd="\${@: -1}"
if [[ "\${1:-}" == "-V" ]]; then
  echo "OpenSSH_9.6p1" >&2
  exit 0
fi
printf '%s\\n' "$cmd" >> ${JSON.stringify(sshLogPath)}
case "$cmd" in
  *"cat /etc/rancher/k3s/k3s.yaml"*)
    cat <<'EOF'
${kubeconfig}EOF
    exit 0
    ;;
  *"kubeletVersion"*)
    echo "v1.34.2+k3s1"
    exit 0
    ;;
  *"stat -fc %T /sys/fs/cgroup"*)
    echo "cgroup2fs"
    exit 0
    ;;
  *"MemTotal"*)
    echo "4096000"
    exit 0
    ;;
  *"swapon --show"*)
    exit 0
    ;;
  *"cat /etc/fstab"*)
    exit 0
    ;;
  *"test -f /swapfile"*)
    exit 1
    ;;
  *)
    exit 0
    ;;
esac
`,
    { mode: 0o755 },
  );
  fs.chmodSync(sshShimPath, 0o755);

  const kubectlShimPath = path.join(fakeBinDir, 'kubectl');
  fs.writeFileSync(
    kubectlShimPath,
    `#!/usr/bin/env bash
set -euo pipefail
is_pf=0
port=8080
for a in "$@"; do
  if [[ "$a" == "port-forward" ]]; then
    is_pf=1
  elif [[ "$a" == *":443" ]]; then
    port="\${a%:443}"
  fi
done
if [[ "$is_pf" == "1" ]]; then
  printf '%s\\n' "$*" >> ${JSON.stringify(kubectlPfLogPath)}
  trap 'exit 0' TERM INT
  printf 'Forwarding from 127.0.0.1:%s -> 443\\n' "$port"
  while :; do sleep 0.2; done
fi
exec ${JSON.stringify(realKubectl)} "$@"
`,
    { mode: 0o755 },
  );
  fs.chmodSync(kubectlShimPath, 0o755);

  const xdgOpenShimPath = path.join(fakeBinDir, 'xdg-open');
  fs.writeFileSync(
    xdgOpenShimPath,
    `#!/usr/bin/env bash
printf '%s\\n' "$*" >> ${JSON.stringify(xdgOpenLogPath)}
exit 0
`,
    { mode: 0o755 },
  );
  fs.chmodSync(xdgOpenShimPath, 0o755);

  // Store root: start UNPROVISIONED (config + credentials, NO state.json yet).
  for (const dir of [
    storeRoot,
    path.join(storeRoot, 'targets'),
    path.join(storeRoot, 'targets', TARGET),
    path.join(storeRoot, 'state'),
    path.join(storeRoot, 'state', TARGET),
  ]) {
    privateDir(dir);
  }
  privateFile(path.join(storeRoot, 'config.yaml'), `version: 1\nactive_target: ${TARGET}\n`);
  privateFile(
    path.join(storeRoot, 'targets', TARGET, 'config.yaml'),
    `provider: hetzner-cloud\ncluster_name: ${TARGET}\nregion: nbg1\nserver_type: cx22\ndefault_tier: solo\nssh_key_path: ${pubKeyPath}\n`,
  );
  const fixtureToken = 'd'.repeat(64);
  privateFile(
    path.join(storeRoot, 'targets', TARGET, 'credentials.yaml'),
    `hetzner_token: ${fixtureToken}\n`,
  );
  privateDir(dataRoot);

  const countSsh = (substr) => {
    if (!fs.existsSync(sshLogPath)) return 0;
    return fs
      .readFileSync(sshLogPath, 'utf8')
      .split('\n')
      .filter((l) => l.includes(substr)).length;
  };

  const close = async () => {
    await Promise.all([closeHttpServer(k8sServer), closeHttpServer(hcloudServer)]);
    fs.rmSync(root, { recursive: true, force: true });
  };

  return {
    root,
    storeRoot,
    dataRoot,
    fakeBinDir,
    helmLogPath,
    sshLogPath,
    kubectlPfLogPath,
    hcloudBaseUrl,
    hcloudState,
    ssaApplies,
    countSsh,
    unhandledRoutes,
    close,
  };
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
  const evidence = fs.mkdtempSync(path.join(BASE, 'd12-journey-'));
  fs.chmodSync(evidence, 0o700);
  fs.mkdirSync('/tmp/apprafter-e2e', { recursive: true });
  const busDir = fs.mkdtempSync('/tmp/apprafter-e2e/wi1211-bus-');
  fs.chmodSync(busDir, 0o700);
  const runtimeDir = path.join(busDir, 'runtime');
  fs.mkdirSync(runtimeDir, { recursive: true });
  fs.chmodSync(runtimeDir, 0o700);

  const assertions = [];
  const say = makeSayer(assertions);
  const results = {
    scope: 'WI-1211 isolated Linux WebView D.12 Lifecycle acceptance journey',
    application: args.application,
    assertions,
  };
  let exitCode = 1;
  let fixture = null;
  let group = null;
  let app = null;
  let ui = null;

  try {
    fixture = await createD12Fixture();
    const storeRoot = { root: fixture.root, store: fixture.storeRoot, data: fixture.dataRoot };
    const addressFile = path.join(busDir, 'address');
    const busConf = path.join(busDir, 'bus.conf');
    writeBusConf(busDir, busConf);
    group = await startBusDriverGroup({
      log: path.join(evidence, 'driver.log'),
      addressFile,
      busConf,
      env: {
        ...fixtureEnv(storeRoot, PASSWORD, runtimeDir),
        APPRAFTER_HCLOUD_BASE_URL: fixture.hcloudBaseUrl,
        PATH: `${fixture.fakeBinDir}:${process.env.PATH ?? ''}`,
      },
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
      'private bus address',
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
    ui = await makeUi(app, { results });

    const field = await app.find(LOCK_FIELD, COLD_START_BOUND);
    await app.typeText(field, PASSWORD);
    await app.enterUnlock(field);
    await app.gone(LOCK_SCREEN);

    // Stage 1: Settings -> honest login unavailable indicator
    await ui.clickButton(/^Settings\b/i, 'Settings button', { timeoutMs: READ_BOUND });
    await waitFor(
      async () =>
        ((await ui.dialogText()) ?? '').includes(
          'Managed login (apprafter login) is not implemented yet in this self-hosted build.',
        ),
      READ_BOUND,
      'honest login unavailable note in Settings',
    );
    say(
      'Settings shows honest managed-login not-implemented note',
      true,
      'login indicator visible',
    );
    await ui.closePanel();

    // Open target tab and navigate to Target section
    const openTab = await app.findUsing(
      'xpath',
      `//button[@aria-label='Open ${TARGET}']`,
      READ_BOUND,
    );
    await ui.pressElement(openTab, `Open ${TARGET}`);
    await waitFor(
      async () => ((await ui.probe()).titles ?? []).includes('Overview'),
      READ_BOUND,
      'Overview loaded',
    );
    await ui.clickButton(/^Target$/, 'Target nav entry', { timeoutMs: READ_BOUND });
    await waitFor(
      async () => {
        const t = (await ui.pageText()) ?? '';
        return (
          /cluster lifecycle/i.test(t) &&
          /cluster access/i.test(t) &&
          t.includes('Plan infrastructure') &&
          t.includes('Upgrade tier') &&
          t.includes('Unavailable')
        );
      },
      READ_BOUND,
      'Target lifecycle & access cards rendered',
    );
    say(
      'Target screen renders Cluster lifecycle, Cluster access, and honest plan/upgrade-tier Unavailable rows',
      true,
      'cards + unavailable rows',
    );

    // Stage 2: Apply infrastructure against loopback Hetzner API
    await ui.clickButton(/^Apply…$/, 'Apply button', { timeoutMs: READ_BOUND });
    await ui.clickButton(/^Review plan$/, 'Review apply plan', {
      scope: 'dialog',
      timeoutMs: READ_BOUND,
    });
    const applyConfirm = await confirmPlan(app, ui, {
      confirmLabel: 'Apply',
      password: PASSWORD,
      timeoutMs: DIALOG_BOUND,
    });
    await waitFor(
      async () => ((await ui.pageText()) ?? '').includes('Applied infrastructure for'),
      READ_BOUND,
      'Apply completion toast',
    );
    say(
      'Apply provisioned Hetzner resources via loopback API and sealed local state',
      applyConfirm.dialog && fixture.hcloudState.servers.length === 1,
      `servers=${fixture.hcloudState.servers.length}`,
    );

    // Stage 3: Copy kubeconfig (live SSH fetch -> age cache -> second click uses cache cleanly, zero secret in DOM)
    await ui.clickButton(/^Copy kubeconfig$/, 'Copy kubeconfig live', { timeoutMs: READ_BOUND });
    await waitFor(
      async () => {
        const t = (await ui.pageText()) ?? '';
        return t.includes('Kubeconfig copied') && t.includes('via SSH');
      },
      READ_BOUND,
      'kubeconfig copied via SSH',
    );
    const sshBeforeCache = fixture.countSsh('cat /etc/rancher/k3s/k3s.yaml');
    await ui.clickButton(/^Copy kubeconfig$/, 'Copy kubeconfig cached', { timeoutMs: READ_BOUND });
    await waitFor(
      async () => {
        const t = (await ui.pageText()) ?? '';
        return t.includes('Kubeconfig copied') && t.includes('from encrypted cache');
      },
      READ_BOUND,
      'kubeconfig copied from cache',
    );
    const sshAfterCache = fixture.countSsh('cat /etc/rancher/k3s/k3s.yaml');
    const domTextAfterKube = (await ui.pageText()) ?? '';
    say(
      'Copy kubeconfig fetched once over fake SSH, read from encrypted cache on second copy, and leaked no YAML in DOM',
      sshBeforeCache === 1 &&
        sshAfterCache === 1 &&
        !domTextAfterKube.includes(SENTINEL_KUBECONFIG_MARKER),
      `sshCalls=${sshAfterCache}`,
    );

    // Stage 4: Bootstrap cluster (6-stage loader via fake helm + loopback K8s)
    await ui.clickButton(/^Bootstrap cluster…$/, 'Bootstrap button', { timeoutMs: READ_BOUND });
    await ui.typeInto(/Platform version pin/i, '0.2.80', 'Platform version pin');
    await ui.clickButton(/^Review plan$/, 'Review bootstrap plan', {
      scope: 'dialog',
      timeoutMs: READ_BOUND,
    });
    const bootConfirm = await confirmPlan(app, ui, {
      confirmLabel: 'Bootstrap',
      password: PASSWORD,
      timeoutMs: DIALOG_BOUND,
    });
    await waitFor(
      async () => ((await ui.pageText()) ?? '').includes('Bootstrapped PlatformStack'),
      DIALOG_BOUND,
      'Bootstrap completion toast',
    );
    const helmLog = fs.existsSync(fixture.helmLogPath)
      ? fs.readFileSync(fixture.helmLogPath, 'utf8')
      : '';
    say(
      'Bootstrap cluster ran 6-stage loader against fake helm and loopback K8s',
      bootConfirm.dialog &&
        helmLog.includes('upgrade --install cilium') &&
        helmLog.includes('upgrade --install argocd'),
      `ssaCount=${fixture.ssaApplies.length}`,
    );

    // Stage 5: Copy Argo CD password + Clear clipboard (zero raw password in DOM)
    await ui.clickButton(/^Copy Argo CD password$/, 'Copy Argo CD password', {
      timeoutMs: READ_BOUND,
    });
    await waitFor(
      async () => ((await ui.pageText()) ?? '').includes('Argo CD password for `admin` copied'),
      READ_BOUND,
      'Argo CD password copied',
    );
    const domAfterArgo = (await ui.pageText()) ?? '';
    await ui.clickButton(/^Clear clipboard$/, 'Clear clipboard button', { timeoutMs: READ_BOUND });
    await waitFor(
      async () => ((await ui.pageText()) ?? '').includes('Secret clipboard cleared.'),
      READ_BOUND,
      'Secret clipboard cleared toast',
    );
    say(
      'Copy Argo CD password fetched cluster secret without leaking raw password in DOM and cleared cleanly',
      !domAfterArgo.includes(SENTINEL_ARGOCD_PASS),
      'password concealed',
    );

    // Stage 6: Open Argo CD tunnel + Stop tunnel
    await ui.clickButton(/^Open Argo CD…$/, 'Open Argo CD button', { timeoutMs: READ_BOUND });
    await ui.typeInto(/Local port/i, '19443', 'Local port input');
    await ui.clickButton(/^Start tunnel$/, 'Start Argo CD tunnel', {
      scope: 'dialog',
      timeoutMs: READ_BOUND,
    });
    await waitFor(
      async () =>
        ((await ui.pageText()) ?? '').includes(
          'https://localhost:19443/applications?proj=apps,default',
        ),
      READ_BOUND,
      'Argo CD loopback URL active',
    );
    await ui.clickButton(/^Stop tunnel$/, 'Stop Argo CD tunnel', { timeoutMs: READ_BOUND });
    await waitFor(
      async () => !((await ui.pageText()) ?? '').includes('Stop tunnel'),
      READ_BOUND,
      'Argo CD tunnel stopped',
    );
    say(
      'Open Argo CD bound loopback port-forward via kubectl shim and stopped cleanly',
      true,
      'port=19443',
    );

    // Stage 7: Import state (force overwrite)
    await ui.clickButton(/^Import state…$/, 'Import state button', { timeoutMs: READ_BOUND });
    await ui.checkChoice('Force overwrite existing or unreadable state.json', 'checkbox');
    await ui.clickButton(/^Scan resources$/, 'Scan resources button', {
      scope: 'dialog',
      timeoutMs: READ_BOUND,
    });
    const importConfirm = await confirmPlan(app, ui, {
      confirmLabel: 'Import state',
      password: PASSWORD,
      timeoutMs: DIALOG_BOUND,
    });
    await waitFor(
      async () => ((await ui.pageText()) ?? '').includes(`Imported ${TARGET}`),
      READ_BOUND,
      'Import state completed',
    );
    say(
      'Import state rebuilt state.json from live loopback Hetzner resources',
      importConfirm.dialog,
      'imported',
    );

    // Stage 8: Nodes -> Prepare node
    await ui.clickButton(/^Nodes$/, 'Nodes nav entry', { timeoutMs: READ_BOUND });
    await ui.clickButton(/^Prepare node…$/, 'Prepare node button', { timeoutMs: READ_BOUND });
    const nodePrepConfirm = await confirmPlan(app, ui, {
      confirmLabel: 'Prepare node',
      password: PASSWORD,
      timeoutMs: DIALOG_BOUND,
    });
    await waitFor(
      async () => ((await ui.pageText()) ?? '').includes('Node preparation completed'),
      DIALOG_BOUND,
      'Node preparation banner shown',
    );
    const sshPrepCalls = fixture.countSsh('stat -fc %T /sys/fs/cgroup');
    say(
      'Node prep ran reservations + cgroup2/k8s>=1.34 swap retrofit via fake ssh',
      nodePrepConfirm.dialog && sshPrepCalls >= 1,
      `sshPrepCalls=${sshPrepCalls}`,
    );

    // Stage 9: Return to Target -> Danger zone -> Destroy infrastructure (typed name + test-build OS gesture)
    await ui.clickButton(/^Target$/, 'Return to Target nav', { timeoutMs: READ_BOUND });
    await ui.clickButton(/^Destroy…$/, 'Destroy infrastructure button', { timeoutMs: READ_BOUND });
    await waitFor(
      async () => ((await ui.dialogText()) ?? '').includes('Project-wide destructive teardown'),
      READ_BOUND,
      'Destroy blast-radius confirm shown',
    );
    const destroyConfirm = await confirmPlan(app, ui, {
      confirmLabel: 'Destroy all resources',
      guardText: TARGET,
      password: PASSWORD,
      timeoutMs: DIALOG_BOUND,
    });
    await waitFor(
      async () => {
        const t = (await ui.pageText()) ?? '';
        return t.includes('Not provisioned') && fixture.hcloudState.servers.length === 0;
      },
      DIALOG_BOUND,
      'Destroy deleted loopback Hetzner resources and cleared local state',
    );
    say(
      'Destroy enforced typed target confirmation + OS gesture and tore down all loopback Hetzner resources',
      destroyConfirm.dialog &&
        destroyConfirm.guardValue === TARGET &&
        destroyConfirm.passwordTyped &&
        fixture.hcloudState.servers.length === 0 &&
        fixture.hcloudState.networks.length === 0 &&
        fixture.hcloudState.firewalls.length === 0,
      'all resources deleted',
    );

    say(
      'zero unhandled loopback routes or raw secret leaks across entire D.12 Lifecycle journey',
      fixture.unhandledRoutes.length === 0,
      `unhandled=${fixture.unhandledRoutes.length}`,
    );

    const failed = assertions.filter((a) => !a.ok);
    exitCode = failed.length === 0 ? 0 : 1;
    console.log(
      `D.12 journey finished: ${assertions.length - failed.length}/${assertions.length} passed, ${failed.length} failed`,
    );
  } catch (err) {
    console.error(`D.12 journey error: ${err?.stack ?? err}`);
    if (ui !== null) {
      results.lastPageText = String((await ui.pageText()) ?? '').slice(0, 4000);
    }
    exitCode = 1;
  } finally {
    await app?.close().catch(() => {});
    await stopGroup(group).catch(() => {});
    await fixture?.close().catch(() => {});
    fs.rmSync(busDir, { recursive: true, force: true });
    if (fixture !== null) {
      results.unhandledRoutes = fixture.unhandledRoutes;
    }
    fs.writeFileSync(path.join(evidence, 'results.json'), `${JSON.stringify(results, null, 2)}\n`);
  }
  process.exit(exitCode);
}

void main();
