// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// WI-1198 — Complete isolated Linux WebView acceptance journey for D.8 Data:
//   1. Real test-build desktop session on owned Xvfb + private D-Bus + WebKitWebDriver,
//      test-build fake OS auth, private 0700/0600 store, loopback Kubernetes API + ephemeral
//      RSA-2048 X.509 controller cert.
//   2. Databases: list -> inspect detail -> create pg DB -> remove with requireText + OS auth.
//   3. Volumes: list -> verify D29 host capacity warning -> create -> remove.
//   4. Secrets: list -> seal client-side (zero plaintext in review DOM; decrypt captured wire
//      SealedSecret via RSA-OAEP SHA-256 + AES-256-GCM to verify exact plaintext round-trip)
//      -> remove with requireText + OS auth.
//   5. Source credentials: list -> inspect detail -> add GitHub PAT with GHCR inference (zero
//      token in review DOM; decrypt captured srccred material) -> rotate token (decrypt rotated
//      material) -> remove dependent cred (blocked until explicit force opt-in -> requireText).

import { spawnSync } from 'node:child_process';
import crypto from 'node:crypto';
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

const statusSuccess = (name) => ({
  kind: 'Status',
  apiVersion: 'v1',
  metadata: { name },
  status: 'Success',
  code: 200,
});

function decryptSealedValue(privateKeyPem, namespace, name, b64Wire) {
  const wire = Buffer.from(b64Wire, 'base64');
  const rsaLen = wire.readUInt16BE(0);
  const rsaBlock = wire.subarray(2, 2 + rsaLen);
  const gcmBlock = wire.subarray(2 + rsaLen);
  const sessionKey = crypto.privateDecrypt(
    {
      key: privateKeyPem,
      padding: crypto.constants.RSA_PKCS1_OAEP_PADDING,
      oaepHash: 'sha256',
      oaepLabel: Buffer.from(`${namespace}/${name}`, 'utf8'),
    },
    rsaBlock,
  );
  const decipher = crypto.createDecipheriv('aes-256-gcm', sessionKey, Buffer.alloc(12, 0));
  decipher.setAuthTag(gcmBlock.subarray(gcmBlock.length - 16));
  return Buffer.concat([
    decipher.update(gcmBlock.subarray(0, gcmBlock.length - 16)),
    decipher.final(),
  ]).toString('utf8');
}

function generateControllerCert(dir) {
  const keyPath = path.join(dir, 'controller.key.pem');
  const certPath = path.join(dir, 'controller.cert.pem');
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
      '1',
      '-subj',
      '/CN=sealed-secrets',
    ],
    { encoding: 'utf8' },
  );
  if (res.status !== 0) {
    throw new Error(`openssl failed (${res.status}): ${res.stderr}`);
  }
  return {
    keyPem: fs.readFileSync(keyPath, 'utf8'),
    certPem: fs.readFileSync(certPath, 'utf8'),
  };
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

async function createD8Fixture() {
  fs.mkdirSync(BASE, { recursive: true });
  fs.chmodSync(BASE, 0o700);
  const root = fs.mkdtempSync(path.join(BASE, 'd8-fixture-'));
  fs.chmodSync(root, 0o700);
  const storeRoot = path.join(root, 'store');
  const dataRoot = path.join(root, 'data');
  const { keyPem, certPem } = generateControllerCert(root);

  let nextUid = 100;
  const namespaces = new Set(['default', 'shop', 'media', 'apprafter-system', 'argocd']);
  const unhandledRoutes = [];
  const dbs = [
    {
      apiVersion: `apprafter.io/${VERSION}`,
      kind: 'SharedDatabase',
      metadata: {
        name: 'orders-db',
        namespace: 'shop',
        uid: 'uid-db-1',
        resourceVersion: '1',
        creationTimestamp: FIXTURE_TIME,
      },
      spec: { type: 'pg', size: 'medium', extensions: [{ name: 'pgvector' }] },
      status: {
        ready: true,
        refCount: 1,
        database: 'cluster:orders-db-pg',
        conditions: [
          {
            type: 'Ready',
            status: 'True',
            reason: 'Ready',
            message: 'Primary instance online',
            lastTransitionTime: FIXTURE_TIME,
          },
        ],
      },
    },
    {
      apiVersion: `apprafter.io/${VERSION}`,
      kind: 'SharedDatabase',
      metadata: {
        name: 'session-cache',
        namespace: 'shop',
        uid: 'uid-db-2',
        resourceVersion: '1',
        creationTimestamp: FIXTURE_TIME,
      },
      spec: { type: 'redis', size: 'small', persistent: true },
      status: {
        ready: true,
        refCount: 0,
        instance: 'deploy:session-cache',
        dbnum: 0,
        conditions: [
          {
            type: 'Ready',
            status: 'True',
            reason: 'Ready',
            message: 'Redis ready',
            lastTransitionTime: FIXTURE_TIME,
          },
        ],
      },
    },
  ];
  const volumes = [
    {
      apiVersion: `apprafter.io/${VERSION}`,
      kind: 'SharedVolume',
      metadata: {
        name: 'uploads',
        namespace: 'media',
        uid: 'uid-vol-1',
        resourceVersion: '1',
        creationTimestamp: FIXTURE_TIME,
      },
      spec: { size: '10Gi' },
      status: {
        ready: true,
        refCount: 1,
        pvcRef: 'media/pvc-uploads',
        capacity: {
          usedBytes: 42_949_672_960,
          capacityBytes: 53_687_091_200,
          scope: 'host',
        },
        conditions: [
          {
            type: 'Ready',
            status: 'True',
            reason: 'Ready',
            message: 'Bound PVC online',
            lastTransitionTime: FIXTURE_TIME,
          },
          {
            type: 'CapacityWarning',
            status: 'True',
            reason: 'HostDiskAbove80',
            message: 'Host disk is above 80% on shared local-path node.',
            lastTransitionTime: FIXTURE_TIME,
          },
        ],
      },
    },
  ];
  const claims = [
    {
      apiVersion: `apprafter.io/${VERSION}`,
      kind: 'ResourceClaim',
      metadata: { name: 'shop-api', namespace: 'shop', uid: 'uid-rc-1', resourceVersion: '1' },
      spec: {
        sharedRef: 'orders-db',
      },
    },
    {
      apiVersion: `apprafter.io/${VERSION}`,
      kind: 'ResourceClaim',
      metadata: { name: 'cms-web', namespace: 'media', uid: 'uid-rc-2', resourceVersion: '1' },
      spec: {
        sharedRef: 'uploads',
      },
    },
  ];
  const sealedSecrets = [
    {
      apiVersion: `bitnami.com/${VERSION}`,
      kind: 'SealedSecret',
      metadata: {
        name: 'app-env',
        namespace: 'shop',
        uid: 'uid-ss-1',
        resourceVersion: '1',
        annotations: {
          'apprafter.io/sealed-at': FIXTURE_TIME,
          'apprafter.io/sealed-by': 'apprafter-cli',
        },
      },
      spec: {
        encryptedData: {
          DATABASE_URL: 'cipher-placeholder-value',
          STRIPE_KEY: 'cipher-placeholder-2',
        },
      },
    },
  ];
  const sourceCredentials = [
    {
      apiVersion: `apprafter.io/${VERSION}`,
      kind: 'SourceCredential',
      metadata: {
        name: 'gh-acme',
        namespace: 'apprafter-system',
        uid: 'uid-sc-1',
        resourceVersion: '1',
        annotations: {
          'apprafter.io/git-username': 'git',
          'apprafter.io/auth-type': 'pat',
        },
      },
      spec: {
        git: {
          backend: { sealedSecretRef: { name: 'srccred-gh-acme-material' } },
          repoPrefixes: ['github.com/acme/'],
        },
        registry: {
          backend: { sealedSecretRef: { name: 'srccred-gh-acme-material' } },
          hosts: ['ghcr.io/acme/'],
        },
      },
      status: {
        conditions: [
          {
            type: 'GitPresent',
            status: 'True',
            reason: 'Reconciled',
            message: 'Derived Argo CD repo-cred ready.',
          },
          {
            type: 'RegistryPresent',
            status: 'True',
            reason: 'Reconciled',
            message: 'Derived pull-secret ready for ghcr.io/acme/.',
          },
        ],
      },
    },
  ];
  const apprafterApps = [
    {
      apiVersion: `apprafter.io/${VERSION}`,
      kind: 'Application',
      metadata: { name: 'shop-api', namespace: 'shop', creationTimestamp: FIXTURE_TIME },
      spec: { base: { env: { DB_URI: { secret: 'app-env/DATABASE_URL' } } } },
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
  const argoApps = [
    {
      apiVersion: `argoproj.io/${VERSION}`,
      kind: 'Application',
      metadata: { name: 'shop-prod', namespace: 'argocd' },
      spec: { source: { repoURL: 'https://github.com/acme/shop' } },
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
          message: 'Ready',
          lastTransitionTime: FIXTURE_TIME,
        },
      ],
    },
  };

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
          verbs: ['get', 'list'],
        },
        {
          name: 'shareddatabases',
          singularName: 'shareddatabase',
          kind: 'SharedDatabase',
          verbs: ['get', 'list', 'create', 'delete', 'patch', 'update'],
        },
        {
          name: 'sharedvolumes',
          singularName: 'sharedvolume',
          kind: 'SharedVolume',
          verbs: ['get', 'list', 'create', 'delete', 'patch', 'update'],
        },
        {
          name: 'resourceclaims',
          singularName: 'resourceclaim',
          kind: 'ResourceClaim',
          verbs: ['get', 'list'],
        },
        {
          name: 'sourcecredentials',
          singularName: 'sourcecredential',
          kind: 'SourceCredential',
          verbs: ['get', 'list', 'create', 'delete', 'patch', 'update'],
        },
      ],
    },
    {
      name: 'bitnami.com',
      resources: [
        {
          name: 'sealedsecrets',
          singularName: 'sealedsecret',
          kind: 'SealedSecret',
          verbs: ['get', 'list', 'create', 'delete', 'patch', 'update'],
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

  const handleNamespacedCollection = (
    items,
    kind,
    apiVersion,
    method,
    ns,
    name,
    rawBody,
    respond,
  ) => {
    if (name === null) {
      if (method === 'GET') {
        return respond(200, {
          apiVersion,
          kind: `${kind}List`,
          metadata: { resourceVersion: '1' },
          items: ns === null ? items : items.filter((i) => i.metadata.namespace === ns),
        });
      }
      if (method === 'POST') {
        const doc = JSON.parse(rawBody || '{}');
        const itemNs = doc?.metadata?.namespace ?? ns ?? 'default';
        const itemName = doc?.metadata?.name;
        const exists = items.some(
          (i) => i.metadata.namespace === itemNs && i.metadata.name === itemName,
        );
        if (exists) {
          return respond(
            409,
            statusFailure(409, 'AlreadyExists', `${kind} "${itemName}" already exists`),
          );
        }
        const created = {
          ...doc,
          apiVersion,
          kind,
          metadata: {
            ...(doc.metadata ?? {}),
            namespace: itemNs,
            uid: `uid-${nextUid++}`,
            resourceVersion: '1',
            creationTimestamp: FIXTURE_TIME,
          },
        };
        items.push(created);
        return respond(201, created);
      }
      return respond(405, statusFailure(405, 'MethodNotAllowed', `method ${method} not allowed`));
    }

    const idx = items.findIndex((i) => i.metadata.namespace === ns && i.metadata.name === name);
    if (method === 'GET') {
      if (idx === -1)
        return respond(404, statusFailure(404, 'NotFound', `${kind} "${name}" not found`));
      return respond(200, items[idx]);
    }
    if (method === 'PUT' || method === 'PATCH') {
      const incoming = JSON.parse(rawBody || '{}');
      if (idx === -1) {
        const created = {
          ...incoming,
          apiVersion,
          kind,
          metadata: {
            ...(incoming.metadata ?? {}),
            name,
            namespace: ns,
            uid: `uid-${nextUid++}`,
            resourceVersion: '1',
            creationTimestamp: FIXTURE_TIME,
          },
        };
        items.push(created);
        return respond(201, created);
      }
      const prev = items[idx];
      const merged =
        method === 'PATCH'
          ? deepMerge(prev, incoming)
          : {
              ...incoming,
              apiVersion,
              kind,
              metadata: {
                ...(incoming.metadata ?? {}),
                name,
                namespace: ns,
                uid: prev.metadata.uid,
              },
            };
      merged.metadata.resourceVersion = String(Number(prev.metadata.resourceVersion ?? '1') + 1);
      items[idx] = merged;
      return respond(200, merged);
    }
    if (method === 'DELETE') {
      if (idx === -1)
        return respond(404, statusFailure(404, 'NotFound', `${kind} "${name}" not found`));
      const targetObj = items[idx];
      if (rawBody) {
        try {
          const opts = JSON.parse(rawBody);
          const pre = opts?.preconditions;
          if (
            (pre?.uid && pre.uid !== targetObj.metadata.uid) ||
            (pre?.resourceVersion && pre.resourceVersion !== targetObj.metadata.resourceVersion)
          ) {
            return respond(409, statusFailure(409, 'Conflict', `${kind} "${name}" conflict`));
          }
        } catch {}
      }
      items.splice(idx, 1);
      return respond(200, statusSuccess(name));
    }
    return respond(405, statusFailure(405, 'MethodNotAllowed', `method ${method} not allowed`));
  };

  const certPath =
    '/api/v1/namespaces/apprafter-system/services/http:sealed-secrets-controller:http/proxy/v1/cert.pem';

  const server = createServer(async (req, res) => {
    const chunks = [];
    for await (const chunk of req) chunks.push(chunk);
    const rawBody = Buffer.concat(chunks).toString('utf8');
    const method = req.method ?? 'GET';
    const { pathname } = new URL(req.url ?? '/', 'http://127.0.0.1');

    const respond = (code, body, contentType = 'application/json') => {
      res.writeHead(code, { 'Content-Type': contentType });
      res.end(contentType === 'application/json' ? JSON.stringify(body) : body);
    };

    if (pathname === certPath && method === 'GET') {
      return respond(200, certPem, 'text/plain');
    }

    if (pathname === '/api/v1/namespaces') {
      if (method === 'GET') {
        return respond(200, {
          apiVersion: 'v1',
          kind: 'NamespaceList',
          metadata: { resourceVersion: '1' },
          items: [...namespaces].map((n) => ({
            apiVersion: 'v1',
            kind: 'Namespace',
            metadata: { name: n },
          })),
        });
      }
      if (method === 'POST') {
        const doc = JSON.parse(rawBody || '{}');
        const nsName = doc?.metadata?.name;
        if (nsName) namespaces.add(nsName);
        return respond(201, { apiVersion: 'v1', kind: 'Namespace', metadata: { name: nsName } });
      }
    }
    const nsMatch = /^\/api\/v1\/namespaces\/([^/]+)$/.exec(pathname);
    if (nsMatch && method === 'GET') {
      const n = nsMatch[1];
      if (!namespaces.has(n))
        return respond(404, statusFailure(404, 'NotFound', `ns "${n}" not found`));
      return respond(200, { apiVersion: 'v1', kind: 'Namespace', metadata: { name: n } });
    }

    const plainSecMatch = /^\/api\/v1\/namespaces\/([^/]+)\/secrets(?:\/([^/]+))?$/.exec(pathname);
    if (plainSecMatch) {
      const [, _ns, name = null] = plainSecMatch;
      if (method === 'GET') {
        return respond(404, statusFailure(404, 'NotFound', `secret "${name}" not found`));
      }
      if (method === 'DELETE') {
        return respond(404, statusFailure(404, 'NotFound', `secret "${name ?? ''}" not found`));
      }
    }

    if (
      pathname === '/apis/apprafter.io/v1alpha1/namespaces/apprafter-system/platformstacks/default'
    ) {
      return respond(200, platformStack);
    }
    if (pathname === '/apis/apprafter.io/v1alpha1/migrationplans') {
      return respond(200, {
        apiVersion: `apprafter.io/${VERSION}`,
        kind: 'MigrationPlanList',
        metadata: { resourceVersion: '1' },
        items: [],
      });
    }
    if (pathname === '/apis/apprafter.io/v1alpha1/resourceclaims') {
      return respond(200, {
        apiVersion: `apprafter.io/${VERSION}`,
        kind: 'ResourceClaimList',
        metadata: { resourceVersion: '1' },
        items: claims,
      });
    }
    const claimsNsMatch =
      /^\/apis\/apprafter\.io\/v1alpha1\/namespaces\/([^/]+)\/resourceclaims$/.exec(pathname);
    if (claimsNsMatch) {
      return respond(200, {
        apiVersion: `apprafter.io/${VERSION}`,
        kind: 'ResourceClaimList',
        metadata: { resourceVersion: '1' },
        items: claims.filter((c) => c.metadata.namespace === claimsNsMatch[1]),
      });
    }
    if (pathname === '/apis/apprafter.io/v1alpha1/applications') {
      return respond(200, {
        apiVersion: `apprafter.io/${VERSION}`,
        kind: 'ApplicationList',
        metadata: { resourceVersion: '1' },
        items: apprafterApps,
      });
    }
    const appNsMatch = /^\/apis\/apprafter\.io\/v1alpha1\/namespaces\/([^/]+)\/applications$/.exec(
      pathname,
    );
    if (appNsMatch) {
      return respond(200, {
        apiVersion: `apprafter.io/${VERSION}`,
        kind: 'ApplicationList',
        metadata: { resourceVersion: '1' },
        items: apprafterApps.filter((a) => a.metadata.namespace === appNsMatch[1]),
      });
    }
    if (pathname === '/apis/argoproj.io/v1alpha1/namespaces/argocd/applications') {
      return respond(200, {
        apiVersion: `argoproj.io/${VERSION}`,
        kind: 'ApplicationList',
        metadata: { resourceVersion: '1' },
        items: argoApps,
      });
    }

    if (pathname === '/apis/apprafter.io/v1alpha1/shareddatabases') {
      return handleNamespacedCollection(
        dbs,
        'SharedDatabase',
        `apprafter.io/${VERSION}`,
        method,
        null,
        null,
        rawBody,
        respond,
      );
    }
    const dbMatch =
      /^\/apis\/apprafter\.io\/v1alpha1\/namespaces\/([^/]+)\/shareddatabases(?:\/([^/]+))?$/.exec(
        pathname,
      );
    if (dbMatch) {
      return handleNamespacedCollection(
        dbs,
        'SharedDatabase',
        `apprafter.io/${VERSION}`,
        method,
        dbMatch[1],
        dbMatch[2] ?? null,
        rawBody,
        respond,
      );
    }

    if (pathname === '/apis/apprafter.io/v1alpha1/sharedvolumes') {
      return handleNamespacedCollection(
        volumes,
        'SharedVolume',
        `apprafter.io/${VERSION}`,
        method,
        null,
        null,
        rawBody,
        respond,
      );
    }
    const volMatch =
      /^\/apis\/apprafter\.io\/v1alpha1\/namespaces\/([^/]+)\/sharedvolumes(?:\/([^/]+))?$/.exec(
        pathname,
      );
    if (volMatch) {
      return handleNamespacedCollection(
        volumes,
        'SharedVolume',
        `apprafter.io/${VERSION}`,
        method,
        volMatch[1],
        volMatch[2] ?? null,
        rawBody,
        respond,
      );
    }

    if (pathname === '/apis/bitnami.com/v1alpha1/sealedsecrets') {
      return handleNamespacedCollection(
        sealedSecrets,
        'SealedSecret',
        `bitnami.com/${VERSION}`,
        method,
        null,
        null,
        rawBody,
        respond,
      );
    }
    const ssMatch =
      /^\/apis\/bitnami\.com\/v1alpha1\/namespaces\/([^/]+)\/sealedsecrets(?:\/([^/]+))?$/.exec(
        pathname,
      );
    if (ssMatch) {
      return handleNamespacedCollection(
        sealedSecrets,
        'SealedSecret',
        `bitnami.com/${VERSION}`,
        method,
        ssMatch[1],
        ssMatch[2] ?? null,
        rawBody,
        respond,
      );
    }

    if (pathname === '/apis/apprafter.io/v1alpha1/sourcecredentials') {
      return handleNamespacedCollection(
        sourceCredentials,
        'SourceCredential',
        `apprafter.io/${VERSION}`,
        method,
        null,
        null,
        rawBody,
        respond,
      );
    }
    const scMatch =
      /^\/apis\/apprafter\.io\/v1alpha1\/namespaces\/([^/]+)\/sourcecredentials(?:\/([^/]+))?$/.exec(
        pathname,
      );
    if (scMatch) {
      return handleNamespacedCollection(
        sourceCredentials,
        'SourceCredential',
        `apprafter.io/${VERSION}`,
        method,
        scMatch[1],
        scMatch[2] ?? null,
        rawBody,
        respond,
      );
    }

    if (pathname === '/openapi/v2' && method === 'GET') {
      res.writeHead(200, { 'Content-Type': 'application/octet-stream' });
      return res.end(Buffer.alloc(0));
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
        resources: [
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
            verbs: ['get', 'list', 'create', 'delete', 'patch'],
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
    unhandledRoutes.push(`${method} ${pathname}`);
    return respond(404, statusFailure(404, 'NotFound', `resource not found: ${pathname}`));
  });

  await new Promise((resolve, reject) =>
    server.once('error', reject).listen(0, '127.0.0.1', resolve),
  );
  const port = server.address().port;
  const baseURL = `http://127.0.0.1:${port}`;
  const kubeconfig = kubeconfigYaml(baseURL);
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
    keyPem,
    sealedSecrets,
    sourceCredentials,
    unhandledRoutes,
    close,
  };
}

async function clickTab(ui, re, what) {
  const node = await ui.waitNode(
    `const b = [...document.querySelectorAll('[role="tab"]')].filter((e) => e.offsetParent !== null).find((x) => (${re}).test((x.innerText ?? x.textContent ?? '').trim()));
     if (!b) return false;
     b.scrollIntoView({ block: 'center', behavior: 'instant' });
     return b;`,
    what,
    READ_BOUND,
  );
  await ui.pressElement(node, what);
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
  const evidence = fs.mkdtempSync(path.join(BASE, 'd8-journey-'));
  fs.chmodSync(evidence, 0o700);
  fs.mkdirSync('/tmp/apprafter-e2e', { recursive: true });
  const busDir = fs.mkdtempSync('/tmp/apprafter-e2e/wi1198-bus-');
  fs.chmodSync(busDir, 0o700);
  const runtimeDir = path.join(busDir, 'runtime');
  fs.mkdirSync(runtimeDir, { recursive: true });
  fs.chmodSync(runtimeDir, 0o700);

  const assertions = [];
  const say = makeSayer(assertions);
  const results = {
    scope: 'WI-1198 isolated Linux WebView D.8 Data acceptance journey',
    application: args.application,
    assertions,
  };
  let exitCode = 1;
  let fixture = null;
  let group = null;
  let app = null;

  try {
    fixture = await createD8Fixture();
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
    const ui = await makeUi(app, { results });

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

    await ui.clickButton(/^Data$/, 'Data nav entry', { timeoutMs: READ_BOUND });

    // Stage 1: Shared databases
    await waitFor(
      async () => ((await ui.pageText()) ?? '').includes('orders-db'),
      READ_BOUND,
      'databases list loaded',
    );
    await clickRowButton(ui, 'orders-db', /^Inspect$/, 'Inspect orders-db');
    await waitFor(
      async () => ((await ui.pageText()) ?? '').includes('cluster:orders-db-pg'),
      READ_BOUND,
      'orders-db detail loaded',
    );
    await ui.clickButton(/^Create database$/, 'Create database button', { timeoutMs: READ_BOUND });
    await ui.typeInto(/\bname\b/i, 'analytics-db', 'db name');
    await ui.typeInto(/\bnamespace\b/i, 'shop', 'db namespace');
    await ui.clickButton(/^Review plan$/, 'Review db create plan', {
      scope: 'dialog',
      timeoutMs: READ_BOUND,
    });
    const dbCreateConfirm = await confirmPlan(app, ui, {
      confirmLabel: 'Create database',
      password: PASSWORD,
      timeoutMs: DIALOG_BOUND,
    });
    say('db create plan previewed and confirmed', dbCreateConfirm.dialog, 'analytics-db');
    await ui.clickButton(/^Done$/, 'Done after db create', {
      scope: 'dialog',
      timeoutMs: READ_BOUND,
    });
    await waitFor(
      async () => ((await ui.pageText()) ?? '').includes('analytics-db'),
      READ_BOUND,
      'analytics-db visible in table',
    );
    await clickRowButton(ui, 'analytics-db', /^Remove$/, 'Remove analytics-db');
    const dbRemConfirm = await confirmPlan(app, ui, {
      confirmLabel: 'Remove database',
      guardText: 'analytics-db',
      password: PASSWORD,
      timeoutMs: DIALOG_BOUND,
    });
    say(
      'db remove required name guard and OS auth',
      dbRemConfirm.dialog && dbRemConfirm.passwordTyped,
      dbRemConfirm.guardValue,
    );
    await ui.clickButton(/^Done$/, 'Done after db remove', {
      scope: 'dialog',
      timeoutMs: READ_BOUND,
    });

    // Stage 2: Shared volumes
    await clickTab(ui, /^Shared volumes/, 'Shared volumes tab');
    await waitFor(
      async () => {
        const text = (await ui.pageText()) ?? '';
        return text.includes('uploads') && /host disk/i.test(text);
      },
      READ_BOUND,
      'volumes list with D29 host disk scope loaded',
    );
    await clickRowButton(ui, 'uploads', /^Inspect$/, 'Inspect uploads');
    await waitFor(
      async () => ((await ui.pageText()) ?? '').includes('Host disk is above 80%'),
      READ_BOUND,
      'uploads CapacityWarning visible',
    );
    await ui.clickButton(/^Create volume$/, 'Create volume button', { timeoutMs: READ_BOUND });
    await ui.typeInto(/\bname\b/i, 'scratch-vol', 'vol name');
    await ui.typeInto(/\bnamespace\b/i, 'media', 'vol namespace');
    await ui.clickButton(/^Review plan$/, 'Review volume create plan', {
      scope: 'dialog',
      timeoutMs: READ_BOUND,
    });
    const volCreateConfirm = await confirmPlan(app, ui, {
      confirmLabel: 'Create volume',
      password: PASSWORD,
      timeoutMs: DIALOG_BOUND,
    });
    say('volume create plan confirmed', volCreateConfirm.dialog, 'scratch-vol');
    await ui.clickButton(/^Done$/, 'Done after volume create', {
      scope: 'dialog',
      timeoutMs: READ_BOUND,
    });
    await clickRowButton(ui, 'scratch-vol', /^Remove$/, 'Remove scratch-vol');
    const volRemConfirm = await confirmPlan(app, ui, {
      confirmLabel: 'Remove volume',
      guardText: 'scratch-vol',
      password: PASSWORD,
      timeoutMs: DIALOG_BOUND,
    });
    say(
      'volume remove confirmed',
      volRemConfirm.dialog && volRemConfirm.passwordTyped,
      volRemConfirm.guardValue,
    );
    await ui.clickButton(/^Done$/, 'Done after volume remove', {
      scope: 'dialog',
      timeoutMs: READ_BOUND,
    });

    // Stage 3: Sealed secrets + RSA-OAEP / AES-GCM decryption check
    await clickTab(ui, /^Secrets/, 'Secrets tab');
    await waitFor(
      async () => ((await ui.pageText()) ?? '').includes('app-env'),
      READ_BOUND,
      'secrets list loaded',
    );
    const sentinel = 'E2E_SEAL_SENTINEL_7741';
    await ui.clickButton(/^Seal secret$/, 'Seal secret button', { timeoutMs: READ_BOUND });
    await ui.typeInto(/\bname\b/i, 'billing-env', 'secret name');
    await ui.typeInto(/\bnamespace\b/i, 'shop', 'secret namespace');
    await ui.typeInto(/\bkey 1\b/i, 'API_TOKEN', 'secret key 1');
    await ui.typeInto(/\bvalue 1\b/i, sentinel, 'secret value 1');
    await ui.clickButton(/^Review plan$/, 'Review seal plan', {
      scope: 'dialog',
      timeoutMs: READ_BOUND,
    });
    const sealConfirm = await confirmPlan(app, ui, {
      confirmLabel: 'Seal secret',
      password: PASSWORD,
      timeoutMs: DIALOG_BOUND,
    });
    say(
      'seal review excluded plaintext sentinel',
      sealConfirm.dialog && !sealConfirm.previewText.includes(sentinel),
      'zero plaintext',
    );
    await ui.clickButton(/^Done$/, 'Done after secret seal', {
      scope: 'dialog',
      timeoutMs: READ_BOUND,
    });
    const sealedBilling = fixture.sealedSecrets.find(
      (s) => s.metadata.namespace === 'shop' && s.metadata.name === 'billing-env',
    );
    const decryptedSecret = sealedBilling
      ? decryptSealedValue(
          fixture.keyPem,
          'shop',
          'billing-env',
          sealedBilling.spec.encryptedData.API_TOKEN,
        )
      : '';
    say(
      'loopback K8s decrypted client-sealed Secret ciphertext matching exact plaintext',
      decryptedSecret === sentinel,
      decryptedSecret === sentinel ? 'matched' : `got ${decryptedSecret.length} bytes`,
    );
    await clickRowButton(ui, 'billing-env', /^Remove$/, 'Remove billing-env');
    const secRemConfirm = await confirmPlan(app, ui, {
      confirmLabel: 'Remove secret',
      guardText: 'billing-env',
      password: PASSWORD,
      timeoutMs: DIALOG_BOUND,
    });
    say(
      'secret remove confirmed',
      secRemConfirm.dialog && secRemConfirm.passwordTyped,
      secRemConfirm.guardValue,
    );
    await ui.clickButton(/^Done$/, 'Done after secret remove', {
      scope: 'dialog',
      timeoutMs: READ_BOUND,
    });

    // Stage 4: Source credentials + GHCR inference + material decryption + rotate + forced remove
    await clickTab(ui, /^Source credentials/, 'Source credentials tab');
    await waitFor(
      async () => ((await ui.pageText()) ?? '').includes('gh-acme'),
      READ_BOUND,
      'source credentials list loaded',
    );
    await clickRowButton(ui, 'gh-acme', /^gh-acme$/, 'Inspect gh-acme');
    await waitFor(
      async () => ((await ui.pageText()) ?? '').includes('srccred-gh-acme-material'),
      READ_BOUND,
      'gh-acme detail shows sealed material notice',
    );
    const addPat = 'ghp_1234567890abcdef1234567890abcdef1234';
    await ui.clickButton(/^Add credential$/, 'Add credential button', { timeoutMs: READ_BOUND });
    await ui.typeInto(/\bname\b/i, 'gh-e2e', 'cred name');
    await ui.typeInto(/repository url prefix/i, 'https://github.com/AcmeE2E', 'repo url prefix');
    await waitFor(
      async () => ((await ui.dialogText()) ?? '').includes('ghcr.io/acmee2e/'),
      READ_BOUND,
      'GHCR registry host inferred',
    );
    await ui.typeInto(/token \/ password/i, addPat, 'cred token');
    await ui.clickButton(/^Review plan$/, 'Review add cred plan', {
      scope: 'dialog',
      timeoutMs: READ_BOUND,
    });
    const addCredConfirm = await confirmPlan(app, ui, {
      confirmLabel: 'Add credential',
      password: PASSWORD,
      timeoutMs: DIALOG_BOUND,
    });
    say(
      'source credential add inferred ghcr.io/acmee2e/ and excluded token from plan',
      addCredConfirm.dialog &&
        addCredConfirm.previewText.includes('ghcr.io/acmee2e/') &&
        !addCredConfirm.previewText.includes(addPat),
      'zero token leak',
    );
    await ui.clickButton(/^Done$/, 'Done after cred add', {
      scope: 'dialog',
      timeoutMs: READ_BOUND,
    });

    const sealedMaterialAdd = fixture.sealedSecrets.find(
      (s) =>
        s.metadata.namespace === 'apprafter-system' &&
        s.metadata.name === 'srccred-gh-e2e-material',
    );
    const decryptedAddPat = sealedMaterialAdd
      ? decryptSealedValue(
          fixture.keyPem,
          'apprafter-system',
          'srccred-gh-e2e-material',
          sealedMaterialAdd.spec.encryptedData.password,
        )
      : '';
    say(
      'loopback K8s decrypted added srccred password',
      decryptedAddPat === addPat,
      decryptedAddPat === addPat ? 'matched' : 'mismatch',
    );

    const rotPat = 'ghp_fedcba0987654321fedcba0987654321fedc';
    await clickRowButton(ui, 'gh-e2e', /^Rotate$/, 'Rotate gh-e2e');
    await ui.typeInto(/new token \/ password/i, rotPat, 'rotated token');
    await ui.clickButton(/^Review plan$/, 'Review rotate plan', {
      scope: 'dialog',
      timeoutMs: READ_BOUND,
    });
    const rotCredConfirm = await confirmPlan(app, ui, {
      confirmLabel: 'Rotate token',
      password: PASSWORD,
      timeoutMs: DIALOG_BOUND,
    });
    say(
      'rotate review excluded token',
      rotCredConfirm.dialog && !rotCredConfirm.previewText.includes(rotPat),
      'zero token leak',
    );
    await ui.clickButton(/^Done$/, 'Done after cred rotate', {
      scope: 'dialog',
      timeoutMs: READ_BOUND,
    });

    const sealedMaterialRot = fixture.sealedSecrets.find(
      (s) =>
        s.metadata.namespace === 'apprafter-system' &&
        s.metadata.name === 'srccred-gh-e2e-material',
    );
    const decryptedRotPat = sealedMaterialRot
      ? decryptSealedValue(
          fixture.keyPem,
          'apprafter-system',
          'srccred-gh-e2e-material',
          sealedMaterialRot.spec.encryptedData.password,
        )
      : '';
    say(
      'loopback K8s decrypted rotated srccred password',
      decryptedRotPat === rotPat,
      decryptedRotPat === rotPat ? 'matched' : 'mismatch',
    );

    // Dependent remove -> force opt-in -> requireText + OS auth
    await clickRowButton(ui, 'gh-acme', /^Remove$/, 'Remove dependent gh-acme');
    await waitFor(
      async () => ((await ui.dialogText()) ?? '').includes('shop-prod'),
      READ_BOUND,
      'dependent Argo CD app gate shown',
    );
    await ui.clickButton(/Force remove despite dependent applications/i, 'Force remove cred', {
      scope: 'dialog',
      timeoutMs: READ_BOUND,
    });
    const remCredConfirm = await confirmPlan(app, ui, {
      confirmLabel: 'Remove credential',
      guardText: 'gh-acme',
      password: PASSWORD,
      timeoutMs: DIALOG_BOUND,
    });
    say(
      'dependent source credential remove required force + name guard + OS auth',
      remCredConfirm.dialog && remCredConfirm.passwordTyped,
      remCredConfirm.guardValue,
    );
    await ui.clickButton(/^Done$/, 'Done after cred remove', {
      scope: 'dialog',
      timeoutMs: READ_BOUND,
    });

    const failed = assertions.filter((a) => !a.ok);
    exitCode = failed.length === 0 ? 0 : 1;
    console.log(
      `D.8 journey finished: ${assertions.length - failed.length}/${assertions.length} passed, ${failed.length} failed`,
    );
  } catch (err) {
    console.error(`D.8 journey error: ${err?.stack ?? err}`);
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
