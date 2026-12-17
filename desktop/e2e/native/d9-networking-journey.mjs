// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// WI-1201 — Complete isolated Linux WebView acceptance journey for D.9 Networking:
//   1. Real test-build desktop session on owned Xvfb + private D-Bus + WebKitWebDriver,
//      test-build fake OS auth, private 0700/0600 store, loopback Hetzner + Cloudflare
//      HTTP mock (`APPRAFTER_HCLOUD_BASE_URL`), loopback Kubernetes API, and ephemeral
//      RSA-2048 X.509 certificate pair via `openssl`.
//   2. `target ip` + initial `target domain list` + `platform egress show`.
//   3. `target cert import`: RSA-2048 cert + key -> SAN preview -> zero private key
//      bytes in DOM -> server-side applied `kubernetes.io/tls` Secret (`apprafter-cli`).
//   4. `target domain add`: register apex domain referencing `origin-tls`, displaying
//      dependent application `web-prod` in the Domains table.
//   5. `target firewall cloudflare-origin`: enable fetches Cloudflare IPv4/IPv6 ranges +
//      pushes Hetzner rules + patches PlatformStack + writes `config.yaml`; disable
//      makes ZERO Cloudflare IP fetches and restores `0.0.0.0/0` & `::/0`.
//   6. `platform egress set`: switch to `strict` via SSA `apprafter-cli-egress`.
//   7. `target domain remove`: dependent-app refusal (`web-prod`) -> explicit force
//      opt-in -> destructive OS confirmation -> removed while Secret `origin-tls` stays.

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
const TOOLS = [
  'xvfb-run',
  'dbus-run-session',
  'dbus-daemon',
  'tauri-driver',
  'WebKitWebDriver',
  'kubectl',
  'openssl',
];

const COLD_START_BOUND = 45_000;
const ADDRESS_BOUND = 15_000;
const READ_BOUND = 25_000;
const DIALOG_BOUND = 25_000;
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

function generateTlsKeypair(dir) {
  const keyPath = path.join(dir, 'origin.key.pem');
  const certPath = path.join(dir, 'origin.cert.pem');
  const res = spawnSync(
    'openssl',
    [
      'req',
      '-x509',
      '-newkey',
      'rsa:2048',
      '-nodes',
      '-keyout',
      keyPath,
      '-out',
      certPath,
      '-days',
      '365',
      '-subj',
      '/CN=apps.example.com',
      '-addext',
      'subjectAltName=DNS:apps.example.com,DNS:*.apps.example.com',
    ],
    { encoding: 'utf8' },
  );
  if (res.status !== 0) {
    throw new Error(`openssl failed (${res.status}): ${res.stderr}`);
  }
  const certPem = fs.readFileSync(certPath, 'utf8');
  const keyPem = fs.readFileSync(keyPath, 'utf8');
  const bodyLines = keyPem
    .split('\n')
    .map((l) => l.trim())
    .filter((l) => l.length > 0 && !l.startsWith('-----'));
  const keySentinel = (bodyLines[0] ?? '').slice(0, 24);
  if (keySentinel.length < 16) {
    throw new Error('unexpectedly short generated key body');
  }
  return { certPem, keyPem, keySentinel };
}

function deepMerge(target, patch) {
  if (typeof patch !== 'object' || patch === null || Array.isArray(patch)) {
    return patch;
  }
  const out =
    typeof target === 'object' && target !== null && !Array.isArray(target) ? { ...target } : {};
  for (const [k, v] of Object.entries(patch)) {
    out[k] = k in out ? deepMerge(out[k], v) : v;
  }
  return out;
}

async function closeHttpServer(server) {
  const stopped = new Promise((resolve) => server.close(resolve));
  try {
    server.closeAllConnections();
  } catch {}
  const bound = new Promise((resolve) => setTimeout(resolve, CLOSE_BOUND_MS).unref?.());
  await Promise.race([stopped, bound]);
}

async function createD9Fixture() {
  fs.mkdirSync(BASE, { recursive: true });
  fs.chmodSync(BASE, 0o700);
  const root = fs.mkdtempSync(path.join(BASE, 'd9-fixture-'));
  fs.chmodSync(root, 0o700);
  const storeRoot = path.join(root, 'store');
  const dataRoot = path.join(root, 'data');
  const { certPem, keyPem, keySentinel } = generateTlsKeypair(root);

  const unhandledRoutes = [];
  let cfFetchCount = 0;
  const firewallRulePosts = [];
  const platformStackPatches = [];
  const secretApplies = [];
  const secrets = [];

  let nextUid = 200;
  let platformStack = {
    apiVersion: `apprafter.io/${VERSION}`,
    kind: 'PlatformStack',
    metadata: {
      name: 'default',
      namespace: 'apprafter-system',
      uid: 'uid-ps-default',
      resourceVersion: '1',
      creationTimestamp: FIXTURE_TIME,
      managedFields: [],
    },
    spec: {
      values: {
        gateway: {
          allowedDomains: [],
        },
      },
      firewall: {
        cloudflareOrigin: false,
      },
      network: {
        egress: {
          profile: 'internet',
        },
      },
    },
    status: {
      currentVersion: '0.2.81',
      conditions: [
        {
          type: 'Ready',
          status: 'True',
          reason: 'Ready',
          message: 'Ready',
          lastTransitionTime: FIXTURE_TIME,
        },
      ],
    },
  };

  const apprafterApps = [
    {
      apiVersion: `apprafter.io/${VERSION}`,
      kind: 'Application',
      metadata: {
        name: 'web-prod',
        namespace: 'default',
        uid: 'uid-app-web-prod',
        resourceVersion: '1',
        creationTimestamp: FIXTURE_TIME,
      },
      spec: {
        base: {
          expose: {
            hostname: 'web.apps.example.com',
          },
        },
      },
      status: {
        conditions: [
          {
            type: 'Ready',
            status: 'True',
            reason: 'Ready',
            message: 'Healthy',
            lastTransitionTime: FIXTURE_TIME,
          },
        ],
      },
    },
  ];

  // Loopback Hetzner Cloud + Cloudflare API mock server (`APPRAFTER_HCLOUD_BASE_URL`).
  const hcloudServer = createServer(async (req, res) => {
    const chunks = [];
    for await (const chunk of req) chunks.push(chunk);
    const rawBody = Buffer.concat(chunks).toString('utf8');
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
    if (method === 'GET' && pathname === '/cloudflare/ips-v4') {
      cfFetchCount += 1;
      res.writeHead(200, { 'Content-Type': 'text/plain' });
      return res.end('173.245.48.0/20\n103.21.244.0/22\n');
    }
    if (method === 'GET' && pathname === '/cloudflare/ips-v6') {
      cfFetchCount += 1;
      res.writeHead(200, { 'Content-Type': 'text/plain' });
      return res.end('2400:cb00::/32\n2606:4700::/32\n');
    }
    if (method === 'POST' && pathname === '/v1/firewalls/99/actions/set_rules') {
      const parsed = JSON.parse(rawBody || '{}');
      firewallRulePosts.push(parsed.rules ?? []);
      return respondJson(201, { actions: [{ id: 1, status: 'success' }] });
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
      name: 'apprafter.io',
      resources: [
        {
          name: 'platformstacks',
          singularName: 'platformstack',
          kind: 'PlatformStack',
          verbs: ['get', 'list', 'patch', 'update'],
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
          verbs: ['get', 'list'],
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

  // Loopback Kubernetes API server.
  let k8sBaseUrl = '';
  const k8sServer = createServer(async (req, res) => {
    const chunks = [];
    for await (const chunk of req) chunks.push(chunk);
    const rawBody = Buffer.concat(chunks).toString('utf8');
    const method = req.method ?? 'GET';
    const url = new URL(req.url ?? '/', 'http://127.0.0.1');
    const pathname = url.pathname;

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
    if (pathname === '/api/v1/namespaces/apprafter-system' && method === 'GET') {
      return respond(200, {
        apiVersion: 'v1',
        kind: 'Namespace',
        metadata: {
          name: 'apprafter-system',
          resourceVersion: '1',
          creationTimestamp: FIXTURE_TIME,
        },
      });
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
            verbs: ['get', 'list', 'create', 'delete', 'patch', 'update'],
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
        resources: group.resources.map((entry) => ({ ...entry, namespaced: true })),
      });
    }

    if (
      pathname === '/apis/apprafter.io/v1alpha1/namespaces/apprafter-system/platformstacks/default'
    ) {
      if (method === 'GET') {
        return respond(200, platformStack);
      }
      if (method === 'PATCH') {
        const patch = JSON.parse(rawBody || '{}');
        const fieldManager = url.searchParams.get('fieldManager');
        platformStackPatches.push({ fieldManager, patch });
        platformStack = deepMerge(platformStack, patch);
        platformStack.metadata.resourceVersion = String(
          Number(platformStack.metadata.resourceVersion ?? '1') + 1,
        );
        return respond(200, platformStack);
      }
    }

    const secretMatch = /^\/api\/v1\/namespaces\/([^/]+)\/secrets(?:\/([^/]+))?$/.exec(pathname);
    if (secretMatch) {
      const [, ns, name = null] = secretMatch;
      if (name === null && method === 'GET') {
        return respond(200, {
          apiVersion: 'v1',
          kind: 'SecretList',
          metadata: { resourceVersion: '1' },
          items: secrets.filter((s) => s.metadata.namespace === ns),
        });
      }
      if (name !== null) {
        const idx = secrets.findIndex(
          (s) => s.metadata.namespace === ns && s.metadata.name === name,
        );
        if (method === 'GET') {
          if (idx === -1) {
            return respond(404, statusFailure(404, 'NotFound', `secret "${name}" not found`));
          }
          return respond(200, secrets[idx]);
        }
        if (method === 'PATCH' || method === 'PUT') {
          const incoming = JSON.parse(rawBody || '{}');
          const fieldManager = url.searchParams.get('fieldManager');
          secretApplies.push({ namespace: ns, name, fieldManager });
          const encodedData = { ...(incoming.data ?? {}) };
          if (incoming.stringData && typeof incoming.stringData === 'object') {
            for (const [k, v] of Object.entries(incoming.stringData)) {
              encodedData[k] = Buffer.from(String(v), 'utf8').toString('base64');
            }
          }
          if (idx === -1) {
            const created = {
              ...incoming,
              apiVersion: 'v1',
              kind: 'Secret',
              data: encodedData,
              metadata: {
                ...(incoming.metadata ?? {}),
                name,
                namespace: ns,
                uid: `uid-sec-${nextUid++}`,
                resourceVersion: '1',
                creationTimestamp: FIXTURE_TIME,
              },
            };
            delete created.stringData;
            secrets.push(created);
            return respond(201, created);
          }
          const updated = deepMerge(secrets[idx], incoming);
          updated.data = encodedData;
          delete updated.stringData;
          updated.metadata.resourceVersion = String(
            Number(secrets[idx].metadata.resourceVersion ?? '1') + 1,
          );
          secrets[idx] = updated;
          return respond(200, updated);
        }
      }
    }

    if (pathname === '/apis/apprafter.io/v1alpha1/applications' && method === 'GET') {
      return respond(200, {
        apiVersion: `apprafter.io/${VERSION}`,
        kind: 'ApplicationList',
        metadata: { resourceVersion: '1' },
        items: apprafterApps,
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
      pathname === '/apis/argoproj.io/v1alpha1/namespaces/argocd/applications' &&
      method === 'GET'
    ) {
      return respond(200, {
        apiVersion: `argoproj.io/${VERSION}`,
        kind: 'ApplicationList',
        metadata: { resourceVersion: '1' },
        items: [],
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
  const targetConfigPath = path.join(storeRoot, 'targets', TARGET, 'config.yaml');
  privateFile(targetConfigPath, `provider: hetzner-cloud\ncluster_name: ${TARGET}\n`);
  privateFile(
    path.join(storeRoot, 'targets', TARGET, 'credentials.yaml'),
    'hetzner_token: test-hcloud-token\n',
  );
  privateFile(
    path.join(storeRoot, 'state', TARGET, '.apprafter', 'state.json'),
    `${JSON.stringify(
      {
        cluster_name: TARGET,
        hetzner_cloud: {
          server_id: 7,
          server_name: 'fixture-node',
          firewall_id: 99,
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
    hcloudBaseUrl,
    targetConfigPath,
    certPem,
    keyPem,
    keySentinel,
    get cfFetchCount() {
      return cfFetchCount;
    },
    firewallRulePosts,
    platformStackPatches,
    secretApplies,
    secrets,
    get platformStack() {
      return platformStack;
    },
    unhandledRoutes,
    close,
  };
}

async function fillTextarea(app, _ui, labelRe, value, what) {
  const script = `const d = [...document.querySelectorAll('[role="dialog"],[role="alertdialog"]')].filter((e) => e.offsetParent !== null && !e.closest('[inert]')).at(-1) ?? document;
    const t = [...d.querySelectorAll('textarea')].filter((e) => e.offsetParent !== null).find((el) => (${labelRe}).test([el.getAttribute('aria-label'), el.placeholder, ...[...(el.labels ?? [])].map((l) => l.innerText)].join(' ')));
    if (!t) return JSON.stringify({ found: false });
    const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, 'value').set;
    setter.call(t, ${JSON.stringify(value)});
    t.dispatchEvent(new Event('input', { bubbles: true }));
    t.dispatchEvent(new Event('change', { bubbles: true }));
    return JSON.stringify({ found: true, len: t.value.length });`;
  const raw = await app.query('POST', '/execute/sync', { script, args: [] });
  const parsed = typeof raw === 'string' ? JSON.parse(raw) : raw;
  if (!parsed?.found || parsed.len !== value.length) {
    throw new Error(`failed to fill textarea ${what}: ${JSON.stringify(parsed)}`);
  }
}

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
  const evidence = fs.mkdtempSync(path.join(BASE, 'd9-journey-'));
  fs.chmodSync(evidence, 0o700);
  fs.mkdirSync('/tmp/apprafter-e2e', { recursive: true });
  const busDir = fs.mkdtempSync('/tmp/apprafter-e2e/wi1201-bus-');
  fs.chmodSync(busDir, 0o700);
  const runtimeDir = path.join(busDir, 'runtime');
  fs.mkdirSync(runtimeDir, { recursive: true });
  fs.chmodSync(runtimeDir, 0o700);

  const assertions = [];
  const say = makeSayer(assertions);
  const results = {
    scope: 'WI-1201 isolated Linux WebView D.9 Networking acceptance journey',
    application: args.application,
    assertions,
  };
  let exitCode = 1;
  let fixture = null;
  let group = null;
  let app = null;
  let ui = null;

  try {
    fixture = await createD9Fixture();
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

    await ui.clickButton(/^Networking$/, 'Networking nav entry', { timeoutMs: READ_BOUND });

    // Stage 1: target ip + initial target domain list + platform egress show
    await waitFor(
      async () => {
        const t = (await ui.pageText()) ?? '';
        return (
          t.includes('203.0.113.10') &&
          t.includes('2a01:4f8:1::1') &&
          t.includes('Open 80 / 443') &&
          t.includes('No registered domains')
        );
      },
      READ_BOUND,
      'initial Networking view loaded',
    );
    say(
      'target ip, firewall posture, and initial empty domains loaded from loopback APIs',
      true,
      '203.0.113.10 + 2a01:4f8:1::1 + Open 80 / 443',
    );

    // Stage 2: target cert import (zero private key leak in review DOM or page DOM)
    await ui.clickButton(/^Import certificate$/, 'Import certificate button', {
      timeoutMs: READ_BOUND,
    });
    await ui.typeInto(/Secret name/i, 'origin-tls', 'cert Secret name');
    await fillTextarea(app, ui, /Certificate PEM/i, fixture.certPem, 'Certificate PEM');
    await fillTextarea(app, ui, /Private key PEM/i, fixture.keyPem, 'Private key PEM');
    await ui.clickButton(/^Review import$/, 'Review import button', {
      scope: 'dialog',
      timeoutMs: READ_BOUND,
    });
    const certConfirm = await confirmPlan(app, ui, {
      confirmLabel: 'Import certificate',
      password: PASSWORD,
      timeoutMs: DIALOG_BOUND,
    });
    say(
      'cert import plan previewed SANs with zero private key bytes in DOM',
      certConfirm.dialog &&
        certConfirm.previewText.includes('apps.example.com') &&
        !certConfirm.previewText.includes(fixture.keySentinel),
      'zero key leak',
    );
    await waitFor(
      async () => ((await ui.pageText()) ?? '').includes('origin-tls'),
      READ_BOUND,
      'origin-tls listed in Imported certificates table',
    );
    const importedSecret = fixture.secrets.find(
      (s) => s.metadata.namespace === 'apprafter-system' && s.metadata.name === 'origin-tls',
    );
    const appliedByCli = fixture.secretApplies.some(
      (a) =>
        a.namespace === 'apprafter-system' &&
        a.name === 'origin-tls' &&
        a.fieldManager === 'apprafter-cli',
    );
    say(
      'loopback K8s received TLS Secret origin-tls via SSA fieldManager apprafter-cli',
      importedSecret !== undefined && appliedByCli,
      importedSecret ? importedSecret.type : 'missing secret',
    );

    // Stage 3: target domain add (apps.example.com referencing origin-tls)
    await ui.clickButton(/^Add domain$/, 'Add domain button', { timeoutMs: READ_BOUND });
    await ui.typeInto(/Apex domain/i, 'apps.example.com', 'apex domain input');
    await ui.clickButton(/^Review domain$/, 'Review domain button', {
      scope: 'dialog',
      timeoutMs: READ_BOUND,
    });
    const domainAddConfirm = await confirmPlan(app, ui, {
      confirmLabel: 'Add domain',
      password: PASSWORD,
      timeoutMs: DIALOG_BOUND,
    });
    say(
      'domain add plan confirmed',
      domainAddConfirm.dialog && domainAddConfirm.previewText.includes('apps.example.com'),
      'apps.example.com',
    );
    await waitFor(
      async () => {
        const t = (await ui.pageText()) ?? '';
        return t.includes('apps.example.com') && t.includes('web-prod');
      },
      READ_BOUND,
      'apps.example.com and dependent app web-prod visible',
    );
    const allowedAfterAdd = fixture.platformStack.spec.values.gateway.allowedDomains ?? [];
    say(
      'loopback PlatformStack allowedDomains updated with apps.example.com',
      allowedAfterAdd.some(
        (d) => d.domain === 'apps.example.com' && d.importedCertRef === 'origin-tls',
      ),
      `count=${allowedAfterAdd.length}`,
    );

    // Stage 4: target firewall cloudflare-origin enable (fetches CF CIDRs) then disable (0 CF fetches)
    await ui.clickButton(/^Restrict to Cloudflare$/, 'Restrict to Cloudflare button', {
      timeoutMs: READ_BOUND,
    });
    const fwEnableConfirm = await confirmPlan(app, ui, {
      confirmLabel: 'Restrict to Cloudflare',
      password: PASSWORD,
      timeoutMs: DIALOG_BOUND,
    });
    await waitFor(
      async () => ((await ui.pageText()) ?? '').includes('Cloudflare only'),
      READ_BOUND,
      'Cloudflare only posture visible',
    );
    const enabledRules = fixture.firewallRulePosts.at(-1) ?? [];
    const http80Restricted = enabledRules.some(
      (r) =>
        r.protocol === 'tcp' &&
        r.port === '80' &&
        Array.isArray(r.source_ips) &&
        r.source_ips.includes('173.245.48.0/20') &&
        !r.source_ips.includes('0.0.0.0/0'),
    );
    const sshOpen = enabledRules.some(
      (r) =>
        r.protocol === 'tcp' &&
        r.port === '22' &&
        Array.isArray(r.source_ips) &&
        r.source_ips.includes('0.0.0.0/0'),
    );
    const cfgOnEnable = fs.readFileSync(fixture.targetConfigPath, 'utf8');
    say(
      'firewall enable fetched Cloudflare ranges (2 calls), restricted 80/443, kept 22 open, updated config + PlatformStack',
      fwEnableConfirm.dialog &&
        fixture.cfFetchCount === 2 &&
        http80Restricted &&
        sshOpen &&
        fixture.platformStack.spec.firewall.cloudflareOrigin === true &&
        cfgOnEnable.includes('cloudflare_origin: true'),
      `cfFetches=${fixture.cfFetchCount}`,
    );

    await ui.clickButton(/^Open to internet$/, 'Open to internet button', {
      timeoutMs: READ_BOUND,
    });
    const fwDisableConfirm = await confirmPlan(app, ui, {
      confirmLabel: 'Open to internet',
      password: PASSWORD,
      timeoutMs: DIALOG_BOUND,
    });
    await waitFor(
      async () => ((await ui.pageText()) ?? '').includes('Open 80 / 443'),
      READ_BOUND,
      'Open 80 / 443 posture restored',
    );
    const disabledRules = fixture.firewallRulePosts.at(-1) ?? [];
    const http80Opened = disabledRules.some(
      (r) =>
        r.protocol === 'tcp' &&
        r.port === '80' &&
        Array.isArray(r.source_ips) &&
        r.source_ips.includes('0.0.0.0/0'),
    );
    say(
      'firewall disable skipped Cloudflare fetch (stayed 2), restored 0.0.0.0/0 on 80/443, and updated PlatformStack',
      fwDisableConfirm.dialog &&
        fixture.cfFetchCount === 2 &&
        http80Opened &&
        fixture.platformStack.spec.firewall.cloudflareOrigin === false,
      `cfFetches=${fixture.cfFetchCount}`,
    );

    // Stage 5: platform egress set -> strict (SSA fieldManager=apprafter-cli-egress)
    await ui.clickButton(/^strict$/, 'Egress strict button', { timeoutMs: READ_BOUND });
    const egressConfirm = await confirmPlan(app, ui, {
      confirmLabel: 'Set egress to strict',
      password: PASSWORD,
      timeoutMs: DIALOG_BOUND,
    });
    await waitFor(
      async () =>
        ((await ui.pageText()) ?? '').includes("Updated platform egress profile to 'strict'"),
      READ_BOUND,
      'egress updated notice visible',
    );
    const egressPatchedByManager = fixture.platformStackPatches.some(
      (p) =>
        p.fieldManager === 'apprafter-cli-egress' &&
        p.patch?.spec?.network?.egress?.profile === 'strict',
    );
    say(
      'platform egress switched to strict via SSA apprafter-cli-egress',
      egressConfirm.dialog &&
        egressPatchedByManager &&
        fixture.platformStack.spec.network.egress.profile === 'strict',
      'strict',
    );

    // Stage 6: target domain remove -> dependent-app refusal -> force opt-in -> OS auth -> kept cert
    await clickRowButton(ui, 'apps.example.com', /^Remove$/, 'Remove apps.example.com');
    await waitFor(
      async () => {
        const dt = (await ui.dialogText()) ?? '';
        return dt.includes('Domain removal blocked') && dt.includes('web-prod');
      },
      READ_BOUND,
      'dependent application gate shown for apps.example.com',
    );
    await ui.checkChoice('Force remove this domain', 'checkbox');
    await ui.clickButton(/^Review forced removal$/, 'Review forced removal button', {
      scope: 'dialog',
      timeoutMs: READ_BOUND,
    });
    const domainRemConfirm = await confirmPlan(app, ui, {
      confirmLabel: 'Remove domain',
      password: PASSWORD,
      timeoutMs: DIALOG_BOUND,
    });
    await waitFor(
      async () => {
        const t = (await ui.pageText()) ?? '';
        return (
          t.includes("Removed domain 'apps.example.com'") &&
          t.includes('No registered domains') &&
          t.includes('origin-tls')
        );
      },
      READ_BOUND,
      'domain removed while imported Secret stayed intact',
    );
    say(
      'dependent domain remove required force opt-in + OS auth and preserved origin-tls Secret',
      domainRemConfirm.dialog &&
        domainRemConfirm.passwordTyped &&
        (fixture.platformStack.spec.values.gateway.allowedDomains ?? []).length === 0,
      'allowedDomains=[]',
    );

    // Final safety & route checks
    const finalText = (await ui.pageText()) ?? '';
    say(
      'no private key sentinel leaked anywhere in page DOM and zero unhandled loopback routes',
      !finalText.includes(fixture.keySentinel) && fixture.unhandledRoutes.length === 0,
      `unhandled=${fixture.unhandledRoutes.length}`,
    );

    const failed = assertions.filter((a) => !a.ok);
    exitCode = failed.length === 0 ? 0 : 1;
    console.log(
      `D.9 journey finished: ${assertions.length - failed.length}/${assertions.length} passed, ${failed.length} failed`,
    );
  } catch (err) {
    console.error(`D.9 journey error: ${err?.stack ?? err}`);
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
