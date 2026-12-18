// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// WI-1204 — Complete isolated Linux WebView acceptance journey for D.10 Platform:
//   1. Real test-build desktop session on owned Xvfb + private D-Bus + WebKitWebDriver,
//      test-build fake OS auth, private 0700/0600 store, loopback Kubernetes API server,
//      loopback Hetzner API (`APPRAFTER_HCLOUD_BASE_URL`), and executable fake `helm` shim.
//   2. Check updates: annotates PlatformStack with `apprafter.io/recheck-requested` and polls
//      until `status.lastChecked` advances.
//   3. Autoscale set (`up-only`) and Default environment set (`staging`).
//   4. Component Freeze (`cilium` resolved from live cluster report -> `Frozen at 1.16.5`)
//      and Unfreeze (`Unpinned`).
//   5. Platform Upgrade (`0.2.85` pin, running upstream recheck first).
//   6. Destructive Platform Rescue: confirms OS auth gesture (`test-build`), runs all 6 loader
//      stages via fake `helm` (`cilium` + `argocd`) and server-side applies (`appprojects`,
//      `Application/platform`, `PlatformStack/default`), verifies ingress datapath readiness.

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
const READ_BOUND = 30_000;
const DIALOG_BOUND = 30_000;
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

const statusFailure = (code, reason, message) => ({
  kind: 'Status',
  apiVersion: 'v1',
  metadata: {},
  status: 'Failure',
  message,
  reason,
  code,
});

function mergePatch(target, patch) {
  if (typeof patch !== 'object' || patch === null || Array.isArray(patch)) {
    return patch;
  }
  const base =
    typeof target === 'object' && target !== null && !Array.isArray(target) ? target : {};
  const out = { ...base };
  for (const [key, value] of Object.entries(patch)) {
    if (value === null) {
      delete out[key];
    } else {
      out[key] = mergePatch(out[key], value);
    }
  }
  return out;
}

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

async function clickRowButton(ui, rowNeedle, buttonRe, what) {
  const node = await ui.waitNode(
    `const rows = [...document.querySelectorAll('table tbody tr')].filter((e) => e.offsetParent !== null);
     const row = rows.find((r) => (r.innerText ?? r.textContent ?? '').includes(${JSON.stringify(rowNeedle)}));
     if (!row) return false;
     const btn = [...row.querySelectorAll('button')].filter((b) => b.offsetParent !== null && !b.disabled).find((b) => (${buttonRe}).test((b.innerText ?? b.textContent ?? '').trim()));
     if (!btn) return false;
     btn.scrollIntoView({ block: 'center', behavior: 'instant' });
     return btn;`,
    what,
    READ_BOUND,
  );
  await ui.pressElement(node, what);
}

async function clickDefaultsChange(ui, rowLabelNeedle, what) {
  const node = await ui.waitNode(
    `const rows = [...document.querySelectorAll('.row')].filter((e) => e.offsetParent !== null);
     const row = rows.find((r) => (r.innerText ?? r.textContent ?? '').includes(${JSON.stringify(rowLabelNeedle)}));
     if (!row) return false;
     const btn = [...row.querySelectorAll('button')].filter((b) => b.offsetParent !== null && !b.disabled).find((b) => /Change/i.test((b.innerText ?? b.textContent ?? '').trim()));
     if (!btn) return false;
     btn.scrollIntoView({ block: 'center', behavior: 'instant' });
     return btn;`,
    what,
    READ_BOUND,
  );
  await ui.pressElement(node, what);
}

async function createD10Fixture() {
  fs.mkdirSync(BASE, { recursive: true });
  fs.chmodSync(BASE, 0o700);
  const root = fs.mkdtempSync(path.join(BASE, 'd10-platform-'));
  fs.chmodSync(root, 0o700);
  const storeRoot = path.join(root, 'store');
  const dataRoot = path.join(root, 'data');
  const fakeBinDir = path.join(root, 'bin');
  privateDir(fakeBinDir);
  const helmLogPath = path.join(root, 'helm.log');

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
  repo) exit 0 ;;
  list) echo "[]" ; exit 0 ;;
  get) echo "{}" ; exit 0 ;;
  upgrade) exit 0 ;;
  *) exit 0 ;;
esac
`,
    { mode: 0o755 },
  );
  fs.chmodSync(helmShimPath, 0o755);

  const unhandledRoutes = [];
  const platformStackPatches = [];
  const rescueSsaApplies = [];
  let recheckCount = 0;

  let platformStack = {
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
      resources: {
        autoscale: {
          mode: 'full',
        },
      },
      overrides: {},
      values: {
        tier: 1,
      },
    },
    status: {
      currentVersion: '0.2.80',
      targetVersion: '0.2.80',
      availableVersion: '0.2.85',
      lastChecked: FIXTURE_TIME,
      componentVersions: {
        cilium: '1.16.5',
        argocd: '7.7.7',
      },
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

  // Loopback Hetzner Cloud API mock server (`APPRAFTER_HCLOUD_BASE_URL`).
  const hcloudServer = createServer(async (req, res) => {
    const chunks = [];
    for await (const chunk of req) chunks.push(chunk);
    const method = req.method ?? 'GET';
    const { pathname } = new URL(req.url ?? '/', 'http://127.0.0.1');
    const respondJson = (code, body) => {
      res.writeHead(code, { 'Content-Type': 'application/json' });
      res.end(JSON.stringify(body));
    };
    if (method === 'GET' && pathname === '/v1/servers/7') {
      return respondJson(200, {
        server: {
          id: 7,
          name: 'fixture-node',
          status: 'running',
          labels: {},
          public_net: {
            ipv4: { ip: '203.0.113.10' },
            ipv6: { ip: '2a01:4f8:1::/64' },
          },
        },
      });
    }
    unhandledRoutes.push(`hcloud:${method} ${pathname}`);
    return respondJson(404, { error: { code: 'not_found', message: `unknown ${pathname}` } });
  });
  await new Promise((resolve, reject) =>
    hcloudServer.once('error', reject).listen(0, '127.0.0.1', resolve),
  );
  const hcloudBaseUrl = `http://127.0.0.1:${hcloudServer.address().port}`;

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

  const crdFixture = (name) => ({
    apiVersion: 'apiextensions.k8s.io/v1',
    kind: 'CustomResourceDefinition',
    metadata: {
      name,
      creationTimestamp: '2026-12-08T12:00:00Z',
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

  const rootApplication = {
    apiVersion: `argoproj.io/${VERSION}`,
    kind: 'Application',
    metadata: {
      name: 'platform',
      namespace: 'argocd',
      resourceVersion: '1',
      creationTimestamp: FIXTURE_TIME,
    },
    status: {
      sync: { status: 'Synced' },
      health: { status: 'Healthy' },
    },
  };

  let k8sBaseUrl = '';
  const k8sServer = createServer(async (req, res) => {
    const chunks = [];
    for await (const chunk of req) chunks.push(chunk);
    const rawBody = Buffer.concat(chunks).toString('utf8');
    const method = req.method ?? 'GET';
    const url = new URL(req.url ?? '/', 'http://127.0.0.1');
    const pathname = url.pathname;
    const fieldSelector = url.searchParams.get('fieldSelector') ?? '';

    const respond = (code, body, contentType = 'application/json') => {
      res.writeHead(code, { 'Content-Type': contentType });
      res.end(contentType === 'application/json' ? JSON.stringify(body) : body);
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

    const address = { clientCIDR: '0.0.0.0/0', serverAddress: k8sBaseUrl.slice('http://'.length) };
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
        resources: [
          {
            name: 'nodes',
            singularName: 'node',
            namespaced: false,
            kind: 'Node',
            verbs: ['get', 'list'],
          },
          {
            name: 'pods',
            singularName: 'pod',
            namespaced: true,
            kind: 'Pod',
            verbs: ['get', 'list'],
          },
          {
            name: 'namespaces',
            singularName: 'namespace',
            namespaced: false,
            kind: 'Namespace',
            verbs: ['get', 'list'],
          },
          {
            name: 'secrets',
            singularName: 'secret',
            namespaced: true,
            kind: 'Secret',
            verbs: ['get', 'list'],
          },
        ],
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
          versions: g.versions.map((v) => ({ groupVersion: `${g.name}/${v}`, version: v })),
          preferredVersion: {
            groupVersion: `${g.name}/${g.versions[0]}`,
            version: g.versions[0],
          },
        })),
      });
    }
    const matchingGroup = groups.find(
      (g) =>
        pathname === `/apis/${g.name}` ||
        g.versions.some((v) => pathname === `/apis/${g.name}/${v}`),
    );
    if (matchingGroup) {
      if (pathname === `/apis/${matchingGroup.name}`) {
        return respond(200, {
          kind: 'APIGroup',
          apiVersion: 'v1',
          name: matchingGroup.name,
          versions: matchingGroup.versions.map((v) => ({
            groupVersion: `${matchingGroup.name}/${v}`,
            version: v,
          })),
          preferredVersion: {
            groupVersion: `${matchingGroup.name}/${matchingGroup.versions[0]}`,
            version: matchingGroup.versions[0],
          },
        });
      }
      const ver = pathname.split('/').pop();
      return respond(200, {
        apiVersion: 'v1',
        kind: 'APIResourceList',
        groupVersion: `${matchingGroup.name}/${ver}`,
        resources: matchingGroup.resources,
      });
    }

    // PlatformStack singleton (read, merge-patch, and rescue SSA apply)
    if (
      pathname === '/apis/apprafter.io/v1alpha1/namespaces/apprafter-system/platformstacks/default'
    ) {
      if (method === 'GET') {
        return respond(200, platformStack);
      }
      if (method === 'PATCH') {
        const contentType = String(req.headers['content-type'] ?? '');
        const fieldManager = url.searchParams.get('fieldManager') ?? '';
        if (contentType.includes('apply-patch')) {
          rescueSsaApplies.push({
            kind: 'PlatformStack',
            namespace: 'apprafter-system',
            name: 'default',
            fieldManager,
          });
          return respond(200, platformStack);
        }
        const patch = JSON.parse(rawBody || '{}');
        platformStackPatches.push({ fieldManager, patch });
        platformStack = mergePatch(platformStack, patch);
        if (patch.metadata?.annotations?.['apprafter.io/recheck-requested']) {
          recheckCount += 1;
          platformStack.status.lastChecked = new Date(Date.now() + 5_000).toISOString();
        }
        platformStack.metadata.resourceVersion = String(
          Number(platformStack.metadata.resourceVersion ?? '1') + 1,
        );
        return respond(200, platformStack);
      }
    }

    // Core v1 reads for Overview/Top & Rescue waits
    if (pathname === '/api/v1/nodes' && method === 'GET') {
      return respond(200, {
        apiVersion: 'v1',
        kind: 'NodeList',
        metadata: { resourceVersion: '1' },
        items: [
          {
            apiVersion: 'v1',
            kind: 'Node',
            metadata: { name: 'fixture-node', creationTimestamp: FIXTURE_TIME },
            status: {
              conditions: [
                {
                  type: 'Ready',
                  status: 'True',
                  lastTransitionTime: FIXTURE_TIME,
                },
              ],
            },
          },
        ],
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
              creationTimestamp: '2026-12-08T12:05:00Z',
            },
          },
        ],
      });
    }

    // Apps & MigrationPlans reads for Overview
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

    // Rescue: argocd-server Deployment wait
    if (
      pathname === '/apis/apps/v1/namespaces/argocd/deployments' ||
      pathname === '/apis/apps/v1/namespaces/argocd/deployments/argocd-server'
    ) {
      if (method === 'GET') {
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
    }

    // Rescue: AppProjects SSA
    const projMatch =
      /^\/apis\/argoproj\.io\/v1alpha1\/namespaces\/argocd\/appprojects\/([^/]+)$/.exec(pathname);
    if (projMatch) {
      const name = projMatch[1];
      if (method === 'PATCH') {
        rescueSsaApplies.push({
          kind: 'AppProject',
          namespace: 'argocd',
          name,
          fieldManager: url.searchParams.get('fieldManager') ?? '',
        });
        return respond(200, {
          apiVersion: `argoproj.io/${VERSION}`,
          kind: 'AppProject',
          metadata: { name, namespace: 'argocd', resourceVersion: '1' },
        });
      }
      if (method === 'GET') {
        return respond(200, {
          apiVersion: `argoproj.io/${VERSION}`,
          kind: 'AppProject',
          metadata: { name, namespace: 'argocd', resourceVersion: '1' },
        });
      }
    }

    // Argo CD Applications list / point / SSA
    if (
      pathname === '/apis/argoproj.io/v1alpha1/namespaces/argocd/applications' &&
      method === 'GET'
    ) {
      const wantPlatform = fieldSelector.includes('metadata.name=platform');
      return respond(200, {
        apiVersion: `argoproj.io/${VERSION}`,
        kind: 'ApplicationList',
        metadata: { resourceVersion: '1' },
        items: wantPlatform ? [rootApplication] : [],
      });
    }
    if (pathname === '/apis/argoproj.io/v1alpha1/namespaces/argocd/applications/platform') {
      if (method === 'GET') {
        return respond(200, rootApplication);
      }
      if (method === 'PATCH') {
        rescueSsaApplies.push({
          kind: 'Application',
          namespace: 'argocd',
          name: 'platform',
          fieldManager: url.searchParams.get('fieldManager') ?? '',
        });
        return respond(200, rootApplication);
      }
    }

    // CRDs (list with fieldSelector or point GET)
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

    // GatewayClass & Gateway waits for Rescue datapath check
    if (
      (pathname === '/apis/gateway.networking.k8s.io/v1/gatewayclasses' ||
        pathname === '/apis/gateway.networking.k8s.io/v1/gatewayclasses/cilium') &&
      method === 'GET'
    ) {
      const gc = {
        apiVersion: 'gateway.networking.k8s.io/v1',
        kind: 'GatewayClass',
        metadata: { name: 'cilium', creationTimestamp: '2026-12-08T12:01:00Z' },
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
          conditions: [
            {
              type: 'Programmed',
              status: 'True',
              lastTransitionTime: FIXTURE_TIME,
            },
          ],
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
      return respond(200, {
        node: { nodeName: 'fixture-node' },
        pods: [],
      });
    }

    unhandledRoutes.push(`k8s:${method} ${pathname}`);
    return respond(404, statusFailure(404, 'NotFound', `resource not found: ${pathname}`));
  });

  await new Promise((resolve, reject) =>
    k8sServer.once('error', reject).listen(0, '127.0.0.1', resolve),
  );
  k8sBaseUrl = `http://127.0.0.1:${k8sServer.address().port}`;
  const kubeconfig = kubeconfigYaml(k8sBaseUrl);
  privateFile(path.join(root, 'kubeconfig.yaml'), kubeconfig);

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
  privateFile(
    path.join(storeRoot, 'targets', TARGET, 'config.yaml'),
    `provider: hetzner-cloud\ncluster_name: ${TARGET}\n`,
  );
  privateFile(
    path.join(storeRoot, 'state', TARGET, '.apprafter', 'state.json'),
    `${JSON.stringify(
      {
        cluster_name: TARGET,
        hetzner_cloud: {
          server_id: 7,
          server_name: 'fixture-node',
          kubeconfig_yaml: kubeconfig,
        },
      },
      null,
      2,
    )}\n`,
  );
  privateDir(dataRoot);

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
    hcloudBaseUrl,
    platformStackPatches,
    rescueSsaApplies,
    get recheckCount() {
      return recheckCount;
    },
    get platformStack() {
      return platformStack;
    },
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
  const evidence = fs.mkdtempSync(path.join(BASE, 'd10-journey-'));
  fs.chmodSync(evidence, 0o700);
  fs.mkdirSync('/tmp/apprafter-e2e', { recursive: true });
  const busDir = fs.mkdtempSync('/tmp/apprafter-e2e/wi1204-bus-');
  fs.chmodSync(busDir, 0o700);
  const runtimeDir = path.join(busDir, 'runtime');
  fs.mkdirSync(runtimeDir, { recursive: true });
  fs.chmodSync(runtimeDir, 0o700);

  const assertions = [];
  const say = makeSayer(assertions);
  const results = {
    scope: 'WI-1204 isolated Linux WebView D.10 Platform acceptance journey',
    application: args.application,
    assertions,
  };
  let exitCode = 1;
  let fixture = null;
  let group = null;
  let app = null;
  let ui = null;

  try {
    fixture = await createD10Fixture();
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

    await ui.clickButton(/^Platform$/, 'Platform nav entry', { timeoutMs: READ_BOUND });
    await waitFor(
      async () => {
        const t = (await ui.pageText()) ?? '';
        return (
          t.includes('0.2.80') &&
          t.includes('cilium') &&
          t.includes('1.16.5') &&
          t.includes('Check updates')
        );
      },
      READ_BOUND,
      'initial Platform view loaded',
    );
    say('initial Platform screen loaded from loopback K8s', true, '0.2.80 + cilium 1.16.5');

    // Stage 1: Check updates (upstream recheck annotation + lastChecked poll)
    await ui.clickButton(/^Check updates$/, 'Check updates button', { timeoutMs: READ_BOUND });
    await waitFor(
      async () => ((await ui.pageText()) ?? '').includes('Upstream check complete'),
      READ_BOUND,
      'upstream recheck completed',
    );
    say(
      'Check updates annotated PlatformStack and waited for lastChecked advance',
      fixture.recheckCount >= 1,
      `recheckCount=${fixture.recheckCount}`,
    );

    // Stage 2: Autoscale set -> up-only
    await clickDefaultsChange(ui, 'Autoscaling', 'Change Autoscaling');
    await ui.checkChoice('Up-only', 'radio');
    await ui.clickButton(/^Review plan$/, 'Review autoscale plan', {
      scope: 'dialog',
      timeoutMs: READ_BOUND,
    });
    const autoscaleConfirm = await confirmPlan(app, ui, {
      confirmLabel: 'Apply autoscale mode',
      password: PASSWORD,
      timeoutMs: DIALOG_BOUND,
    });
    await waitFor(
      async () => ((await ui.pageText()) ?? '').includes('Autoscaling set to up-only'),
      READ_BOUND,
      'autoscale banner shown',
    );
    say(
      'autoscale mode updated to up-only on loopback PlatformStack',
      autoscaleConfirm.dialog && fixture.platformStack.spec.resources.autoscale.mode === 'up-only',
      'up-only',
    );

    // Stage 3: Default environment set -> staging
    await clickDefaultsChange(ui, 'Default environment', 'Change Default environment');
    await ui.typeInto(/Default environment/i, 'staging', 'Default environment input');
    await ui.clickButton(/^Review plan$/, 'Review env plan', {
      scope: 'dialog',
      timeoutMs: READ_BOUND,
    });
    const envConfirm = await confirmPlan(app, ui, {
      confirmLabel: 'Apply default environment',
      password: PASSWORD,
      timeoutMs: DIALOG_BOUND,
    });
    await waitFor(
      async () => ((await ui.pageText()) ?? '').includes('Default environment set to staging'),
      READ_BOUND,
      'default environment banner shown',
    );
    say(
      'defaultEnvironment updated to staging on loopback PlatformStack',
      envConfirm.dialog && fixture.platformStack.spec.defaultEnvironment === 'staging',
      'staging',
    );

    // Stage 4: Component Freeze (resolved from live cluster status) -> Unfreeze
    await clickRowButton(ui, 'cilium', /^Freeze$/, 'Freeze cilium');
    await ui.clickButton(/^Review freeze plan$/, 'Review freeze plan', {
      scope: 'dialog',
      timeoutMs: READ_BOUND,
    });
    const freezeConfirm = await confirmPlan(app, ui, {
      confirmLabel: 'Freeze component',
      password: PASSWORD,
      timeoutMs: DIALOG_BOUND,
    });
    await waitFor(
      async () => {
        const t = (await ui.pageText()) ?? '';
        return t.includes('Component cilium frozen at 1.16.5') && t.includes('Frozen at 1.16.5');
      },
      READ_BOUND,
      'cilium frozen at 1.16.5',
    );
    say(
      'cilium frozen via cluster-resolved version 1.16.5',
      freezeConfirm.dialog && fixture.platformStack.spec.overrides?.cilium?.pin === '1.16.5',
      'pin=1.16.5',
    );

    await clickRowButton(ui, 'cilium', /^Unfreeze$/, 'Unfreeze cilium');
    await ui.clickButton(/^Review unfreeze plan$/, 'Review unfreeze plan', {
      scope: 'dialog',
      timeoutMs: READ_BOUND,
    });
    const unfreezeConfirm = await confirmPlan(app, ui, {
      confirmLabel: 'Unfreeze component',
      password: PASSWORD,
      timeoutMs: DIALOG_BOUND,
    });
    await waitFor(
      async () => ((await ui.pageText()) ?? '').includes('Component cilium unfrozen'),
      READ_BOUND,
      'cilium unfrozen',
    );
    say(
      'cilium unfrozen and override cleared from PlatformStack spec',
      unfreezeConfirm.dialog && fixture.platformStack.spec.overrides?.cilium === undefined,
      'unpinned',
    );

    // Stage 5: Upgrade with upstream recheck -> pin 0.2.85
    await ui.clickButton(/^Upgrade$/, 'Upgrade button', { timeoutMs: READ_BOUND });
    await ui.checkChoice('Pin to an explicit platform version', 'radio');
    await ui.typeInto(/Target version/i, '0.2.85', 'Upgrade target version');
    await ui.clickButton(/^Review plan$/, 'Review upgrade plan', {
      scope: 'dialog',
      timeoutMs: READ_BOUND,
    });
    const upgradeConfirm = await confirmPlan(app, ui, {
      confirmLabel: 'Pin version',
      password: PASSWORD,
      timeoutMs: DIALOG_BOUND,
    });
    await waitFor(
      async () => ((await ui.pageText()) ?? '').includes('Platform pinned to 0.2.85'),
      READ_BOUND,
      'upgrade pin applied',
    );
    say(
      'upgrade executed upstream recheck and pinned PlatformStack to 0.2.85',
      upgradeConfirm.dialog &&
        fixture.recheckCount >= 2 &&
        fixture.platformStack.spec.pin === '0.2.85',
      `recheckCount=${fixture.recheckCount}, pin=${fixture.platformStack.spec.pin}`,
    );

    // Stage 6: Destructive Platform Rescue (OS gesture -> fake helm + SSA applies)
    await ui.clickButton(/^Rescue$/, 'Rescue button', { timeoutMs: READ_BOUND });
    await waitFor(
      async () => ((await ui.dialogText()) ?? '').includes('Disruptive control-plane recovery'),
      READ_BOUND,
      'destructive rescue modal shown',
    );
    await ui.clickButton(/^Review rescue plan$/, 'Review rescue plan', {
      scope: 'dialog',
      timeoutMs: READ_BOUND,
    });
    const rescueConfirm = await confirmPlan(app, ui, {
      confirmLabel: 'Confirm platform rescue',
      password: PASSWORD,
      timeoutMs: DIALOG_BOUND,
    });
    await waitFor(
      async () => ((await ui.pageText()) ?? '').includes('Platform rescue complete'),
      READ_BOUND,
      'platform rescue completed',
    );
    const helmLog = fs.existsSync(fixture.helmLogPath)
      ? fs.readFileSync(fixture.helmLogPath, 'utf8')
      : '';
    const hasHelmSteps =
      helmLog.includes('repo add cilium') &&
      helmLog.includes('upgrade --install cilium') &&
      helmLog.includes('repo add argo') &&
      helmLog.includes('upgrade --install argocd');
    const hasSsaSteps =
      fixture.rescueSsaApplies.some((s) => s.kind === 'AppProject' && s.name === 'default') &&
      fixture.rescueSsaApplies.some((s) => s.kind === 'Application' && s.name === 'platform') &&
      fixture.rescueSsaApplies.some((s) => s.kind === 'PlatformStack' && s.name === 'default');
    say(
      'destructive rescue required OS gesture, ran fake helm steps, and applied AppProjects/platform/PlatformStack',
      rescueConfirm.dialog && rescueConfirm.passwordTyped && hasHelmSteps && hasSsaSteps,
      `ssaCount=${fixture.rescueSsaApplies.length}`,
    );

    say(
      'zero unhandled loopback routes across entire D.10 Platform journey',
      fixture.unhandledRoutes.length === 0,
      `unhandled=${fixture.unhandledRoutes.length}`,
    );

    const failed = assertions.filter((a) => !a.ok);
    exitCode = failed.length === 0 ? 0 : 1;
    console.log(
      `D.10 journey finished: ${assertions.length - failed.length}/${assertions.length} passed, ${failed.length} failed`,
    );
  } catch (err) {
    console.error(`D.10 journey error: ${err?.stack ?? err}`);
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
