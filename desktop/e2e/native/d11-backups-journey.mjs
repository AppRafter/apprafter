// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// WI-1208 — Complete isolated Linux WebView acceptance journey for D.11 Backups, Export & Restore:
//   1. Real test-build desktop session on owned Xvfb + private D-Bus + WebKitWebDriver,
//      test-build fake OS auth, private 0700/0600 store, loopback Kubernetes API server,
//      and executable fake `restic` shim (`PATH` override).
//   2. Schedule & Status (`backup status`, `backup set`, `backup run`, `backup disable`,
//      `backup enable` with DR confirmation & sealed-secrets client encryption).
//   3. Snapshots (`backup list`, All clusters toggle, `backup show` row inspector,
//      on-demand local `backup create`, unencrypted `export`).
//   4. Maintenance & Restore (`backup check`, `backup unlock`, destructive `backup prune`
//      with OS auth gesture, destructive `restore` with exact target-name confirmation + OS gesture).
//   5. Secret non-leak verification: sentinel restic/S3 credentials never appear anywhere in DOM.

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
const SENTINEL_PASS = 'SENTINEL_RESTIC_PASS_9911';
const SENTINEL_S3_SECRET = 'SENTINEL_S3_SECRET_8822';
const CLUSTER_UID = '11111111-2222-3333-4444-555555555555';
const OTHER_UID = 'aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee';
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
  return fs.readFileSync(certPath, 'utf8');
}

async function createD11Fixture() {
  fs.mkdirSync(BASE, { recursive: true });
  fs.chmodSync(BASE, 0o700);
  const root = fs.mkdtempSync(path.join(BASE, 'd11-backups-'));
  fs.chmodSync(root, 0o700);
  const storeRoot = path.join(root, 'store');
  const dataRoot = path.join(root, 'data');
  const fakeBinDir = path.join(root, 'bin');
  const exportDir = path.join(root, 'export-out');
  privateDir(fakeBinDir);

  const controllerCertPem = generateControllerCert(root);
  const reconfInitFlag = path.join(root, 'reconf.initialized');
  const forgottenFlag = path.join(root, 'restic.forgotten');
  const resticLogPath = path.join(root, 'restic.log');

  const snapshotsAll = [
    {
      id: '2222222222222222aaaa111111111111',
      short_id: '22222222',
      time: '2026-12-09T03:00:00Z',
      hostname: TARGET,
      tags: [`${CLUSTER_UID}-2026-12-09T03:00:00Z`, `cluster:${TARGET}`],
    },
    {
      id: '1111111111111111bbbb222222222222',
      short_id: '11111111',
      time: '2026-12-08T03:00:00Z',
      hostname: TARGET,
      tags: [`${CLUSTER_UID}-2026-12-08T03:00:00Z`, `cluster:${TARGET}`],
    },
    {
      id: '3333333333333333cccc333333333333',
      short_id: '33333333',
      time: '2026-12-07T04:00:00Z',
      hostname: 'other-cluster',
      tags: [`${OTHER_UID}-2026-12-07T04:00:00Z`],
    },
    {
      id: '4444444444444444dddd444444444444',
      short_id: '44444444',
      time: '2026-12-01T03:00:00Z',
      hostname: 'apprafter-backup',
      tags: ['legacy-run'],
    },
    {
      id: '5555555555555555eeee555555555555',
      short_id: '55555555',
      time: '2024-01-01T03:00:00Z',
      hostname: TARGET,
      tags: [`${CLUSTER_UID}-2024-01-01T03:00:00Z`, `cluster:${TARGET}`],
    },
  ];
  const snapshotsPruned = [snapshotsAll[0]];

  const manifestJson = {
    manifestVersion: 2,
    clusterId: TARGET,
    createdAt: '2026-12-09T03:00:00Z',
    platformVersion: '0.2.85',
    namespaces: ['demo'],
    secretNamespaces: ['demo'],
    resources: [
      { namespace: 'demo', kind: 'Application', name: 'api' },
      {
        namespace: 'demo',
        kind: 'ResourceClaim',
        name: 'cache',
        claim_type: 'redis',
        no_data: true,
      },
    ],
  };
  const restoreManifestJson = {
    manifestVersion: 2,
    clusterId: TARGET,
    createdAt: '2026-12-09T03:00:00Z',
    platformVersion: '0.2.85',
    namespaces: ['demo'],
    secretNamespaces: ['demo'],
    resources: [
      { namespace: 'demo', kind: 'Application', name: 'api' },
      {
        namespace: 'demo',
        kind: 'ResourceClaim',
        name: 'cache',
        claimType: 'redis',
        noData: true,
      },
    ],
  };

  const resticShimPath = path.join(fakeBinDir, 'restic');
  fs.writeFileSync(
    resticShimPath,
    `#!/usr/bin/env bash
set -euo pipefail
printf '%s\\n' "$*" >> ${JSON.stringify(resticLogPath)}
if [[ "\${1:-}" == "version" ]]; then
  echo "restic 0.17.1 compiled with go1.23.0 on linux/amd64"
  exit 0
fi
repo=""
target=""
cmd=""
subcmd=""
prev=""
for a in "$@"; do
  if [[ "$prev" == "-r" || "$prev" == "--repo" ]]; then repo="$a"; fi
  if [[ "$prev" == "--target" ]]; then target="$a"; fi
  prev="$a"
  case "$a" in
    cat|init|snapshots|ls|dump|stats|backup|check|unlock|forget|prune|restore)
      if [[ -z "$cmd" ]]; then cmd="$a"; fi
      ;;
    config)
      subcmd="$a"
      ;;
  esac
done
case "$cmd" in
  cat)
    if [[ "$subcmd" == "config" && "$repo" == *"reconfigured"* && ! -f ${JSON.stringify(reconfInitFlag)} ]]; then
      echo "Fatal: config does not exist" >&2
      exit 1
    fi
    echo '{"id":"fixture-repo"}'
    ;;
  init)
    : > ${JSON.stringify(reconfInitFlag)}
    echo "created restic repository"
    ;;
  snapshots)
    if [[ -f ${JSON.stringify(forgottenFlag)} ]]; then
      printf '%s' ${JSON.stringify(JSON.stringify(snapshotsPruned))}
    else
      printf '%s' ${JSON.stringify(JSON.stringify(snapshotsAll))}
    fi
    ;;
  ls)
    printf '%s\\n%s\\n%s\\n' \
      '{"struct_type":"snapshot","id":"2222222222222222aaaa111111111111"}' \
      '{"struct_type":"node","type":"file","path":"/tmp/staging/data/manifest.json"}' \
      '{"struct_type":"node","type":"file","path":"/tmp/staging/data/secrets/demo/api.json"}'
    ;;
  dump)
    printf '%s' ${JSON.stringify(JSON.stringify(manifestJson))}
    ;;
  stats)
    printf '%s' '{"total_size":148920320,"snapshots_count":3}'
    ;;
  backup)
    cat >/dev/null || true
    printf '%s\\n' '{"message_type":"summary","snapshot_id":"deadbeef12345678"}'
    ;;
  forget)
    : > ${JSON.stringify(forgottenFlag)}
    printf '[]'
    ;;
  check|unlock|prune)
    exit 0
    ;;
  restore)
    mkdir -p "$target"
    printf '%s' ${JSON.stringify(JSON.stringify(restoreManifestJson))} > "$target/manifest.json"
    exit 0
    ;;
  *)
    echo "unexpected restic command: $*" >&2
    exit 1
    ;;
esac
`,
    { mode: 0o755 },
  );
  fs.chmodSync(resticShimPath, 0o755);

  const unhandledRoutes = [];
  const sealedSecrets = [];
  const manualJobs = [];

  let platformStack = {
    apiVersion: `apprafter.io/${VERSION}`,
    kind: 'PlatformStack',
    metadata: {
      name: 'default',
      namespace: 'apprafter-system',
      resourceVersion: '1',
      creationTimestamp: FIXTURE_TIME,
      annotations: {},
    },
    spec: {
      domain: 'apps.example.com',
      defaultEnvironment: 'production',
      backup: {
        enabled: true,
        bucket: 's3:https://nbg1.your-objectstorage.com/apprafter-prod/clusters/prod-eu',
        clusterName: TARGET,
        schedule: '0 3 * * *',
        checkSchedule: '0 6 * * 0',
        timeZone: 'Europe/Berlin',
        stagingMode: 'sequential',
        credentialRef: { name: 'apprafter-backup-creds' },
        retention: {
          keepDaily: 7,
          keepWeekly: 4,
          keepMonthly: 6,
          enforce: 'check',
        },
      },
    },
    status: {
      currentVersion: '0.2.85',
      conditions: [
        {
          type: 'Ready',
          status: 'True',
          reason: 'Reconciled',
          message: 'PlatformStack reconciled cleanly.',
          lastTransitionTime: FIXTURE_TIME,
        },
        {
          type: 'BackupHealthy',
          status: 'True',
          reason: 'LatestBackupSucceeded',
          message: 'Scheduled backup completed cleanly.',
          lastTransitionTime: '2026-12-09T03:01:49Z',
        },
        {
          type: 'BackupRetention',
          status: 'True',
          reason: 'PolicyCheckMode',
          message: 'Retention enforcement is set to check.',
          lastTransitionTime: '2026-12-09T03:01:49Z',
        },
      ],
    },
  };

  let cronJob = {
    apiVersion: 'batch/v1',
    kind: 'CronJob',
    metadata: { name: 'apprafter-backup', namespace: 'apprafter-system', resourceVersion: '1' },
    spec: {
      schedule: '0 3 * * *',
      suspend: false,
      jobTemplate: {
        spec: {
          template: {
            spec: {
              restartPolicy: 'Never',
              containers: [{ name: 'backup', image: 'ghcr.io/omnixal/apprafter-backup:0.2.85' }],
            },
          },
        },
      },
    },
  };

  const backupStatusConfigMap = {
    apiVersion: 'v1',
    kind: 'ConfigMap',
    metadata: {
      name: 'apprafter-backup-status',
      namespace: 'apprafter-system',
      resourceVersion: '1',
    },
    data: {
      lastSuccess: '2026-12-09T03:01:49Z',
      lastRunFormat: 'sequential',
      lastCheck: '2026-12-08T06:00:38Z',
      lastCheckResult: 'ok',
      repoStatsAt: '2026-12-09T03:01:55Z',
      repoBytes: '148920320',
      repoSnapshots: '4',
      repoBlobs: '320',
    },
  };

  const clusterSecrets = [
    {
      apiVersion: 'v1',
      kind: 'Secret',
      metadata: {
        name: 'apprafter-backup-creds',
        namespace: 'apprafter-system',
        resourceVersion: '1',
      },
      type: 'Opaque',
      data: {
        S3_ACCESS_KEY_ID: Buffer.from('AKIA_CLUSTER').toString('base64'),
        S3_SECRET_ACCESS_KEY: Buffer.from(SENTINEL_S3_SECRET).toString('base64'),
        RESTIC_PASSWORD: Buffer.from(SENTINEL_PASS).toString('base64'),
        S3_REGION: Buffer.from('eu-central-1').toString('base64'),
      },
    },
  ];

  let demoApp = {
    apiVersion: `apprafter.io/${VERSION}`,
    kind: 'Application',
    metadata: { name: 'api', namespace: 'demo', resourceVersion: '1' },
    spec: {
      base: { image: 'nginx:1.27', replicas: 2 },
    },
    status: { ready: true },
  };

  let demoClaim = {
    apiVersion: `apprafter.io/${VERSION}`,
    kind: 'ResourceClaim',
    metadata: { name: 'cache', namespace: 'demo', resourceVersion: '1' },
    spec: { type: 'redis' },
    status: { ready: true },
  };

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
      name: 'batch',
      versions: ['v1'],
      resources: [
        {
          name: 'jobs',
          singularName: 'job',
          namespaced: true,
          kind: 'Job',
          verbs: ['get', 'list', 'create', 'patch'],
        },
        {
          name: 'cronjobs',
          singularName: 'cronjob',
          namespaced: true,
          kind: 'CronJob',
          verbs: ['get', 'list', 'patch'],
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
          verbs: ['get', 'list', 'create', 'patch', 'update'],
        },
        {
          name: 'resourceclaims',
          singularName: 'resourceclaim',
          namespaced: true,
          kind: 'ResourceClaim',
          verbs: ['get', 'list', 'create', 'patch', 'update'],
        },
        {
          name: 'migrationplans',
          singularName: 'migrationplan',
          namespaced: true,
          kind: 'MigrationPlan',
          verbs: ['get', 'list'],
        },
        {
          name: 'sourcecredentials',
          singularName: 'sourcecredential',
          namespaced: true,
          kind: 'SourceCredential',
          verbs: ['get', 'list', 'create', 'patch', 'update'],
        },
        {
          name: 'sharedvolumes',
          singularName: 'sharedvolume',
          namespaced: true,
          kind: 'SharedVolume',
          verbs: ['get', 'list', 'create', 'patch', 'update'],
        },
        {
          name: 'shareddatabases',
          singularName: 'shareddatabase',
          namespaced: true,
          kind: 'SharedDatabase',
          verbs: ['get', 'list', 'create', 'patch', 'update'],
        },
      ],
    },
    {
      name: 'postgresql.cnpg.io',
      versions: ['v1'],
      resources: [
        {
          name: 'clusters',
          singularName: 'cluster',
          namespaced: true,
          kind: 'Cluster',
          verbs: ['get', 'list'],
        },
      ],
    },
    {
      name: 'metrics.k8s.io',
      versions: ['v1beta1'],
      resources: [
        {
          name: 'nodes',
          singularName: 'node',
          namespaced: false,
          kind: 'NodeMetrics',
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
      ],
    },
    {
      name: 'bitnami.com',
      versions: [VERSION],
      resources: [
        {
          name: 'sealedsecrets',
          singularName: 'sealedsecret',
          namespaced: true,
          kind: 'SealedSecret',
          verbs: ['get', 'list', 'create', 'patch', 'update'],
        },
      ],
    },
  ];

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
            verbs: ['get', 'list', 'create', 'patch'],
          },
          {
            name: 'configmaps',
            singularName: 'configmap',
            namespaced: true,
            kind: 'ConfigMap',
            verbs: ['get', 'list'],
          },
          {
            name: 'secrets',
            singularName: 'secret',
            namespaced: true,
            kind: 'Secret',
            verbs: ['get', 'list', 'create', 'patch'],
          },
        ],
      });
    }
    if (pathname === '/apis') {
      return respond(200, {
        kind: 'APIGroupList',
        apiVersion: 'v1',
        groups: groups.map((g) => ({
          name: g.name,
          versions: g.versions.map((v) => ({ groupVersion: `${g.name}/${v}`, version: v })),
          preferredVersion: { groupVersion: `${g.name}/${g.versions[0]}`, version: g.versions[0] },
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

    // Sealed-secrets controller public certificate proxy
    if (
      pathname ===
        '/api/v1/namespaces/apprafter-system/services/http:sealed-secrets-controller:http/proxy/v1/cert.pem' &&
      method === 'GET'
    ) {
      return respond(200, controllerCertPem, 'application/x-pem-file');
    }

    // Namespaces
    if (pathname === '/api/v1/namespaces/kube-system' && method === 'GET') {
      return respond(200, {
        apiVersion: 'v1',
        kind: 'Namespace',
        metadata: { name: 'kube-system', uid: CLUSTER_UID },
      });
    }
    const nsMatch = /^\/api\/v1\/namespaces\/([^/]+)$/.exec(pathname);
    if (nsMatch) {
      const ns = nsMatch[1];
      if (method === 'GET' || method === 'PATCH' || method === 'PUT') {
        return respond(200, { apiVersion: 'v1', kind: 'Namespace', metadata: { name: ns } });
      }
    }
    if (pathname === '/api/v1/namespaces' && method === 'POST') {
      const obj = JSON.parse(rawBody || '{}');
      return respond(201, obj);
    }

    // PlatformStack singleton
    if (
      pathname === '/apis/apprafter.io/v1alpha1/namespaces/apprafter-system/platformstacks/default'
    ) {
      if (method === 'GET') return respond(200, platformStack);
      if (method === 'PATCH') {
        const patch = JSON.parse(rawBody || '{}');
        platformStack = mergePatch(platformStack, patch);
        platformStack.metadata.resourceVersion = String(
          Number(platformStack.metadata.resourceVersion ?? '1') + 1,
        );
        return respond(200, platformStack);
      }
    }

    // CronJob & Jobs
    if (pathname === '/apis/batch/v1/namespaces/apprafter-system/cronjobs/apprafter-backup') {
      if (method === 'GET') return respond(200, cronJob);
      if (method === 'PATCH') {
        cronJob = mergePatch(cronJob, JSON.parse(rawBody || '{}'));
        return respond(200, cronJob);
      }
    }
    if (pathname === '/apis/batch/v1/namespaces/apprafter-system/jobs') {
      if (method === 'GET') {
        return respond(200, {
          apiVersion: 'batch/v1',
          kind: 'JobList',
          metadata: { resourceVersion: '1' },
          items: [
            {
              apiVersion: 'batch/v1',
              kind: 'Job',
              metadata: {
                name: 'apprafter-backup-289012',
                namespace: 'apprafter-system',
                ownerReferences: [{ kind: 'CronJob', name: 'apprafter-backup' }],
              },
              status: {
                succeeded: 1,
                startTime: '2026-12-09T03:00:04Z',
                completionTime: '2026-12-09T03:01:49Z',
                conditions: [{ type: 'Complete', status: 'True' }],
              },
            },
            ...manualJobs,
          ],
        });
      }
      if (method === 'POST') {
        const created = JSON.parse(rawBody || '{}');
        manualJobs.push({
          ...created,
          status: {
            active: 0,
            succeeded: 1,
            startTime: '2026-12-09T12:00:00Z',
            completionTime: '2026-12-09T12:00:15Z',
            conditions: [{ type: 'Complete', status: 'True' }],
          },
        });
        return respond(201, created);
      }
    }
    const jobItemMatch = /^\/apis\/batch\/v1\/namespaces\/apprafter-system\/jobs\/([^/]+)$/.exec(
      pathname,
    );
    if (jobItemMatch && method === 'GET') {
      const found = manualJobs.find((j) => j.metadata?.name === jobItemMatch[1]);
      if (found) return respond(200, found);
      return respond(404, statusFailure(404, 'NotFound', `job ${jobItemMatch[1]} not found`));
    }

    // ConfigMap status
    if (
      pathname === '/api/v1/namespaces/apprafter-system/configmaps/apprafter-backup-status' &&
      method === 'GET'
    ) {
      return respond(200, backupStatusConfigMap);
    }

    // Secrets
    if (pathname === '/api/v1/secrets' && method === 'GET') {
      return respond(200, {
        apiVersion: 'v1',
        kind: 'SecretList',
        metadata: { resourceVersion: '1' },
        items: clusterSecrets,
      });
    }
    const secItemMatch = /^\/api\/v1\/namespaces\/([^/]+)\/secrets\/([^/]+)$/.exec(pathname);
    if (secItemMatch) {
      const [, ns, name] = secItemMatch;
      const found = clusterSecrets.find(
        (s) => s.metadata.namespace === ns && s.metadata.name === name,
      );
      if (method === 'GET') {
        return found
          ? respond(200, found)
          : respond(404, statusFailure(404, 'NotFound', `secret ${ns}/${name} not found`));
      }
      if (method === 'PATCH' || method === 'PUT') {
        const body = JSON.parse(rawBody || '{}');
        return respond(200, { ...body, metadata: { name, namespace: ns } });
      }
    }
    if (pathname === '/api/v1/namespaces/apprafter-system/secrets' && method === 'GET') {
      return respond(200, {
        apiVersion: 'v1',
        kind: 'SecretList',
        metadata: { resourceVersion: '1' },
        items: clusterSecrets,
      });
    }

    // SealedSecrets
    if (pathname === '/apis/bitnami.com/v1alpha1/sealedsecrets' && method === 'GET') {
      return respond(200, {
        apiVersion: `bitnami.com/${VERSION}`,
        kind: 'SealedSecretList',
        metadata: { resourceVersion: '1' },
        items: sealedSecrets,
      });
    }
    const ssCollMatch =
      /^\/apis\/bitnami\.com\/v1alpha1\/namespaces\/([^/]+)\/sealedsecrets(?:\/([^/]+))?$/.exec(
        pathname,
      );
    if (ssCollMatch) {
      const [, ns, name] = ssCollMatch;
      if (method === 'GET') {
        if (name) {
          const found = sealedSecrets.find(
            (s) => s.metadata?.namespace === ns && s.metadata?.name === name,
          );
          return found
            ? respond(200, found)
            : respond(404, statusFailure(404, 'NotFound', `sealedsecret ${ns}/${name} not found`));
        }
        return respond(200, {
          apiVersion: `bitnami.com/${VERSION}`,
          kind: 'SealedSecretList',
          metadata: { resourceVersion: '1' },
          items: sealedSecrets,
        });
      }
      if (method === 'POST' || method === 'PATCH' || method === 'PUT') {
        const obj = JSON.parse(rawBody || '{}');
        const stored = {
          ...obj,
          metadata: { ...(obj.metadata ?? {}), namespace: ns, name: name ?? obj.metadata?.name },
        };
        sealedSecrets.push(stored);
        return respond(method === 'POST' ? 201 : 200, stored);
      }
    }

    // Core Nodes & Pods for Overview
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
              conditions: [{ type: 'Ready', status: 'True', lastTransitionTime: FIXTURE_TIME }],
            },
          },
        ],
      });
    }
    if (
      (pathname === '/api/v1/pods' ||
        pathname === '/api/v1/namespaces/kube-system/pods' ||
        pathname === '/api/v1/namespaces/apprafter-system/pods') &&
      method === 'GET'
    ) {
      return respond(200, {
        apiVersion: 'v1',
        kind: 'PodList',
        metadata: { resourceVersion: '1' },
        items: pathname.includes('apprafter-system')
          ? []
          : [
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

    // Applications & ResourceClaims
    if (
      (pathname === '/apis/apprafter.io/v1alpha1/applications' ||
        pathname === '/apis/apprafter.io/v1alpha1/namespaces/demo/applications') &&
      method === 'GET'
    ) {
      return respond(200, {
        apiVersion: `apprafter.io/${VERSION}`,
        kind: 'ApplicationList',
        metadata: { resourceVersion: '1' },
        items: [demoApp],
      });
    }
    if (pathname === '/apis/apprafter.io/v1alpha1/namespaces/demo/applications/api') {
      if (method === 'GET') return respond(200, demoApp);
      if (method === 'PATCH' || method === 'PUT') {
        demoApp = mergePatch(demoApp, JSON.parse(rawBody || '{}'));
        return respond(200, demoApp);
      }
    }
    if (
      (pathname === '/apis/apprafter.io/v1alpha1/resourceclaims' ||
        pathname === '/apis/apprafter.io/v1alpha1/namespaces/demo/resourceclaims') &&
      method === 'GET'
    ) {
      return respond(200, {
        apiVersion: `apprafter.io/${VERSION}`,
        kind: 'ResourceClaimList',
        metadata: { resourceVersion: '1' },
        items: [demoClaim],
      });
    }
    if (pathname === '/apis/apprafter.io/v1alpha1/namespaces/demo/resourceclaims/cache') {
      if (method === 'GET') return respond(200, demoClaim);
      if (method === 'PATCH' || method === 'PUT') {
        demoClaim = mergePatch(demoClaim, JSON.parse(rawBody || '{}'));
        return respond(200, demoClaim);
      }
    }
    if (
      (pathname === '/apis/argoproj.io/v1alpha1/applications' ||
        pathname === '/apis/argoproj.io/v1alpha1/namespaces/argocd/applications') &&
      method === 'GET'
    ) {
      return respond(200, {
        apiVersion: `argoproj.io/${VERSION}`,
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
      (pathname === '/apis/apprafter.io/v1alpha1/sourcecredentials' ||
        /^\/apis\/apprafter\.io\/v1alpha1\/namespaces\/[^/]+\/sourcecredentials$/.test(pathname)) &&
      method === 'GET'
    ) {
      return respond(200, {
        apiVersion: `apprafter.io/${VERSION}`,
        kind: 'SourceCredentialList',
        metadata: { resourceVersion: '1' },
        items: [],
      });
    }
    if (
      (pathname === '/apis/apprafter.io/v1alpha1/sharedvolumes' ||
        /^\/apis\/apprafter\.io\/v1alpha1\/namespaces\/[^/]+\/sharedvolumes$/.test(pathname)) &&
      method === 'GET'
    ) {
      return respond(200, {
        apiVersion: `apprafter.io/${VERSION}`,
        kind: 'SharedVolumeList',
        metadata: { resourceVersion: '1' },
        items: [],
      });
    }
    if (
      (pathname === '/apis/apprafter.io/v1alpha1/shareddatabases' ||
        /^\/apis\/apprafter\.io\/v1alpha1\/namespaces\/[^/]+\/shareddatabases$/.test(pathname)) &&
      method === 'GET'
    ) {
      return respond(200, {
        apiVersion: `apprafter.io/${VERSION}`,
        kind: 'SharedDatabaseList',
        metadata: { resourceVersion: '1' },
        items: [],
      });
    }
    if (
      (pathname === '/apis/postgresql.cnpg.io/v1/clusters' ||
        /^\/apis\/postgresql\.cnpg\.io\/v1\/namespaces\/[^/]+\/clusters$/.test(pathname)) &&
      method === 'GET'
    ) {
      return respond(200, {
        apiVersion: 'postgresql.cnpg.io/v1',
        kind: 'ClusterList',
        metadata: { resourceVersion: '1' },
        items: [],
      });
    }
    if (pathname === '/apis/metrics.k8s.io/v1beta1/nodes' && method === 'GET') {
      return respond(200, {
        apiVersion: 'metrics.k8s.io/v1beta1',
        kind: 'NodeMetricsList',
        metadata: { resourceVersion: '1' },
        items: [
          {
            apiVersion: 'metrics.k8s.io/v1beta1',
            kind: 'NodeMetrics',
            metadata: { name: 'fixture-node' },
            timestamp: FIXTURE_TIME,
            window: '30s',
            usage: { cpu: '150m', memory: '512Mi' },
          },
        ],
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
    await closeHttpServer(k8sServer);
    fs.rmSync(root, { recursive: true, force: true });
  };

  return {
    root,
    storeRoot,
    dataRoot,
    fakeBinDir,
    exportDir,
    resticLogPath,
    sealedSecrets,
    manualJobs,
    unhandledRoutes,
    get platformStack() {
      return platformStack;
    },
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
  const evidence = fs.mkdtempSync(path.join(BASE, 'd11-journey-'));
  fs.chmodSync(evidence, 0o700);
  fs.mkdirSync('/tmp/apprafter-e2e', { recursive: true });
  const busDir = fs.mkdtempSync('/tmp/apprafter-e2e/wi1208-bus-');
  fs.chmodSync(busDir, 0o700);
  const runtimeDir = path.join(busDir, 'runtime');
  fs.mkdirSync(runtimeDir, { recursive: true });
  fs.chmodSync(runtimeDir, 0o700);

  const assertions = [];
  const say = makeSayer(assertions);
  const results = {
    scope: 'WI-1208 isolated Linux WebView D.11 Backups acceptance journey',
    application: args.application,
    assertions,
  };
  let exitCode = 1;
  let fixture = null;
  let group = null;
  let app = null;
  let ui = null;

  try {
    fixture = await createD11Fixture();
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

    // Navigate to Backups
    await ui.clickButton(/^Backups$/, 'Backups nav entry', { timeoutMs: READ_BOUND });
    await waitFor(
      async () => {
        const t = (await ui.pageText()) ?? '';
        return (
          t.includes('s3:https://nbg1.your-objectstorage.com/apprafter-prod/clusters/prod-eu') &&
          t.includes('7d / 4w / 6m') &&
          t.includes('apprafter-backup-289012')
        );
      },
      READ_BOUND,
      'initial Backups view loaded',
    );
    say('initial Backups screen loaded from loopback K8s', true, '7d / 4w / 6m');

    // Stage 1: backup set (keep-daily -> 14)
    await ui.clickButton(/^Edit setting$/, 'Edit setting button', { timeoutMs: READ_BOUND });
    await ui.clickButton(/^keep-daily$/, 'keep-daily selector', {
      scope: 'dialog',
      timeoutMs: READ_BOUND,
    });
    await ui.typeInto(/Value for keep-daily/i, '14', 'keep-daily value');
    await ui.clickButton(/^Review plan$/, 'Review backup set plan', {
      scope: 'dialog',
      timeoutMs: READ_BOUND,
    });
    const setConfirm = await confirmPlan(app, ui, {
      confirmLabel: 'Apply setting',
      password: PASSWORD,
      timeoutMs: DIALOG_BOUND,
    });
    await waitFor(
      async () => {
        const t = (await ui.pageText()) ?? '';
        return t.includes('Updated keep-daily') && t.includes('14d / 4w / 6m');
      },
      READ_BOUND,
      'backup set updated retention',
    );
    say(
      'backup set updated keep-daily to 14 on loopback PlatformStack',
      setConfirm.dialog && fixture.platformStack.spec.backup.retention.keepDaily === 14,
      'keepDaily=14',
    );

    // Stage 2: backup run (manual Job)
    await ui.clickButton(/^Run scheduled backup$/, 'Run scheduled backup', {
      timeoutMs: READ_BOUND,
    });
    await ui.clickButton(/^Review plan$/, 'Review backup run plan', {
      scope: 'dialog',
      timeoutMs: READ_BOUND,
    });
    const runConfirm = await confirmPlan(app, ui, {
      confirmLabel: 'Start backup job',
      password: PASSWORD,
      timeoutMs: DIALOG_BOUND,
    });
    await waitFor(
      async () =>
        ((await ui.pageText()) ?? '').includes('Manual backup job apprafter-backup-manual-'),
      READ_BOUND,
      'manual backup job created notice',
    );
    say(
      'backup run dispatched manual CronJob Job',
      runConfirm.dialog && fixture.manualJobs.length >= 1,
      `manualJobs=${fixture.manualJobs.length}`,
    );

    // Stage 3: backup disable -> verify disabled state
    await ui.clickButton(/^Disable schedule$/, 'Disable schedule', { timeoutMs: READ_BOUND });
    await ui.clickButton(/^Review plan$/, 'Review disable plan', {
      scope: 'dialog',
      timeoutMs: READ_BOUND,
    });
    const disableConfirm = await confirmPlan(app, ui, {
      confirmLabel: 'Disable backups',
      password: PASSWORD,
      timeoutMs: DIALOG_BOUND,
    });
    await waitFor(
      async () => {
        const t = (await ui.pageText()) ?? '';
        return t.includes('Scheduled backups disabled') && t.includes('Disabled');
      },
      READ_BOUND,
      'backup schedule disabled',
    );
    say(
      'backup disable patched spec.backup.enabled=false',
      disableConfirm.dialog && fixture.platformStack.spec.backup.enabled === false,
      'enabled=false',
    );

    // Stage 4: backup enable (Reconfigure with DR confirmation check + sealed credentials)
    await ui.clickButton(/^Reconfigure$/, 'Reconfigure button', { timeoutMs: READ_BOUND });
    await ui.typeInto(
      /Bucket or s3: URL/i,
      's3:https://s3.example/prod-reconfigured',
      'Bucket input',
    );
    await ui.typeInto(/Restic passphrase/i, SENTINEL_PASS, 'Passphrase input');
    await ui.typeInto(/S3 access key ID/i, 'AKIA_FIXTURE', 'S3 access key input');
    await ui.typeInto(/S3 secret access key/i, SENTINEL_S3_SECRET, 'S3 secret key input');
    await ui.clickButton(/^Review plan$/, 'Review enable without DR confirmation', {
      scope: 'dialog',
      timeoutMs: READ_BOUND,
    });
    await waitFor(
      async () =>
        /explicitly confirm that your restic passphrase is saved off-cluster/i.test(
          (await ui.dialogText()) ?? '',
        ),
      READ_BOUND,
      'DR confirmation refusal shown',
    );
    await ui.checkChoice('I have saved the restic passphrase', 'checkbox');
    await ui.clickButton(/^Review plan$/, 'Review enable with DR confirmation', {
      scope: 'dialog',
      timeoutMs: READ_BOUND,
    });
    const enableConfirm = await confirmPlan(app, ui, {
      confirmLabel: 'Enable backups',
      password: PASSWORD,
      timeoutMs: DIALOG_BOUND,
    });
    await waitFor(
      async () => {
        const t = (await ui.pageText()) ?? '';
        return (
          t.includes('Scheduled backups enabled') &&
          t.includes('s3:https://s3.example/prod-reconfigured')
        );
      },
      READ_BOUND,
      'reconfigured backups enabled',
    );
    const pageAfterEnable = (await ui.pageText()) ?? '';
    const noSecretLeakOnEnable =
      !pageAfterEnable.includes(SENTINEL_PASS) &&
      !pageAfterEnable.includes(SENTINEL_S3_SECRET) &&
      !enableConfirm.previewText.includes(SENTINEL_PASS) &&
      !enableConfirm.previewText.includes(SENTINEL_S3_SECRET);
    say(
      'backup enable enforced DR confirmation, sealed secret via controller cert, initialized repo, and leaked zero credentials',
      enableConfirm.dialog && fixture.sealedSecrets.length >= 1 && noSecretLeakOnEnable,
      `sealed=${fixture.sealedSecrets.length}`,
    );

    // Stage 5: Snapshots sub-tab (`backup list`, `All clusters`, `backup show`, `backup create`, `export`)
    const snapTab = await app.findUsing(
      'xpath',
      "//button[@role='tab'][contains(., 'Snapshots')]",
      READ_BOUND,
    );
    await ui.pressElement(snapTab, 'Snapshots tab');
    await waitFor(
      async () => ((await ui.pageText()) ?? '').includes('22222222'),
      READ_BOUND,
      'snapshots loaded',
    );
    await ui.checkChoice('All clusters', 'checkbox');
    await ui.clickButton(/^Load snapshots$/, 'Reload snapshots with All clusters', {
      timeoutMs: READ_BOUND,
    });
    await waitFor(
      async () => ((await ui.pageText()) ?? '').includes('33333333'),
      READ_BOUND,
      'other cluster snapshot loaded',
    );

    // Inspect row via backup show (scroll first cell into view and click it)
    const row22 = await ui.waitNode(
      `const row = [...document.querySelectorAll('table tbody tr')].find((r) => r.offsetParent !== null && (r.innerText ?? '').includes('22222222'));
       const cell = row?.querySelector('td');
       if (!cell) return false;
       cell.scrollIntoView({ block: 'center', behavior: 'instant' });
       return cell;`,
      'snapshot row 22222222',
      READ_BOUND,
    );
    await ui.activate(row22, 'snapshot row 22222222');
    await waitFor(
      async () => ((await ui.dialogText()) ?? '').includes('Application · demo/api'),
      READ_BOUND,
      'snapshot detail modal loaded',
    );
    await ui.clickButton(/^Close$/, 'Close snapshot detail', {
      scope: 'dialog',
      timeoutMs: READ_BOUND,
    });
    say('backup list (with All clusters) and backup show inspector verified', true);

    // Create local on-demand snapshot
    await ui.clickButton(/^Create snapshot$/, 'Create snapshot button', { timeoutMs: READ_BOUND });
    await ui.typeInto(/Restic passphrase/i, SENTINEL_PASS, 'Local snapshot passphrase');
    await ui.clickButton(/^Review plan$/, 'Review create plan', {
      scope: 'dialog',
      timeoutMs: READ_BOUND,
    });
    const createConfirm = await confirmPlan(app, ui, {
      confirmLabel: 'Create snapshot',
      password: PASSWORD,
      timeoutMs: DIALOG_BOUND,
    });
    await waitFor(
      async () => ((await ui.pageText()) ?? '').includes('On-demand snapshot created'),
      READ_BOUND,
      'on-demand snapshot notice',
    );
    say(
      'backup create completed against local restic repo',
      createConfirm.dialog &&
        !((await ui.pageText()) ?? '').includes(SENTINEL_PASS) &&
        !createConfirm.previewText.includes(SENTINEL_PASS),
    );

    // Plaintext export to isolated exportDir
    await ui.clickButton(/^Export plaintext$/, 'Export plaintext button', {
      timeoutMs: READ_BOUND,
    });
    await ui.typeInto(/Output directory/i, fixture.exportDir, 'Export directory input');
    await ui.clickButton(/^Review plan$/, 'Review export plan', {
      scope: 'dialog',
      timeoutMs: READ_BOUND,
    });
    const exportConfirm = await confirmPlan(app, ui, {
      confirmLabel: 'Export files',
      password: PASSWORD,
      timeoutMs: DIALOG_BOUND,
    });
    await waitFor(
      async () => ((await ui.pageText()) ?? '').includes('Unencrypted export complete'),
      READ_BOUND,
      'plaintext export complete',
    );
    say(
      'export wrote unencrypted manifest.json in isolated export directory',
      exportConfirm.dialog && fs.existsSync(path.join(fixture.exportDir, 'manifest.json')),
      fixture.exportDir,
    );

    // Stage 6: Maintenance & Restore (`check`, `unlock`, destructive `prune`, destructive `restore`)
    const maintTab = await app.findUsing(
      'xpath',
      "//button[@role='tab'][contains(., 'Maintenance')]",
      READ_BOUND,
    );
    await ui.pressElement(maintTab, 'Maintenance & Restore tab');

    // backup check
    await ui.clickButton(/^Verify repository$/, 'Verify repository', { timeoutMs: READ_BOUND });
    await ui.clickButton(/^Review plan$/, 'Review check plan', {
      scope: 'dialog',
      timeoutMs: READ_BOUND,
    });
    const checkConfirm = await confirmPlan(app, ui, {
      confirmLabel: 'Run check',
      password: PASSWORD,
      timeoutMs: DIALOG_BOUND,
    });
    await waitFor(
      async () => ((await ui.pageText()) ?? '').includes('Repository index check passed'),
      READ_BOUND,
      'backup check passed',
    );
    say('backup check passed cleanly', checkConfirm.dialog);

    // backup unlock
    await ui.clickButton(/^Remove stale locks$/, 'Remove stale locks', { timeoutMs: READ_BOUND });
    await ui.clickButton(/^Review plan$/, 'Review unlock plan', {
      scope: 'dialog',
      timeoutMs: READ_BOUND,
    });
    const unlockConfirm = await confirmPlan(app, ui, {
      confirmLabel: 'Unlock repository',
      password: PASSWORD,
      timeoutMs: DIALOG_BOUND,
    });
    await waitFor(
      async () => ((await ui.pageText()) ?? '').includes('Stale locks removed'),
      READ_BOUND,
      'backup unlock completed',
    );
    say('backup unlock completed cleanly', unlockConfirm.dialog);

    // destructive backup prune (tighten retention override to 1d/1w/1m so older runs are pruned)
    await ui.clickButton(/^Prune snapshots$/, 'Prune snapshots', { timeoutMs: READ_BOUND });
    await ui.typeInto(/Keep daily/i, '1', 'Prune keep-daily');
    await ui.typeInto(/Keep weekly/i, '1', 'Prune keep-weekly');
    await ui.typeInto(/Keep monthly/i, '1', 'Prune keep-monthly');
    await ui.clickButton(/^Review prune plan$/, 'Review prune plan', {
      scope: 'dialog',
      timeoutMs: READ_BOUND,
    });
    const pruneConfirm = await confirmPlan(app, ui, {
      confirmLabel: 'Prune snapshots',
      password: PASSWORD,
      timeoutMs: DIALOG_BOUND,
    });
    await waitFor(
      async () => /Pruned \d+ old run/.test((await ui.pageText()) ?? ''),
      READ_BOUND,
      'backup prune completed',
    );
    say(
      'destructive backup prune required OS auth gesture and updated last-prune annotation',
      pruneConfirm.dialog &&
        pruneConfirm.passwordTyped &&
        Boolean(fixture.platformStack.metadata?.annotations?.['apprafter.io/last-prune']),
    );

    // destructive restore with exact target-name confirmation + OS gesture
    await ui.clickButton(/^Restore from backup$/, 'Restore from backup', { timeoutMs: READ_BOUND });
    await ui.typeInto(
      new RegExp(`Confirm target name.*"${TARGET}"`, 'i'),
      TARGET,
      'Restore confirmation target name',
    );
    await ui.clickButton(/^Review restore plan$/, 'Review restore plan', {
      scope: 'dialog',
      timeoutMs: READ_BOUND,
    });
    const restoreConfirm = await confirmPlan(app, ui, {
      confirmLabel: 'Restore cluster',
      password: PASSWORD,
      timeoutMs: DIALOG_BOUND,
    });
    await waitFor(
      async () => ((await ui.pageText()) ?? '').includes('Cluster restore completed'),
      READ_BOUND,
      'cluster restore completed',
    );
    const finalPage = (await ui.pageText()) ?? '';
    say(
      'destructive restore enforced target-name guard + OS gesture and leaked zero credentials',
      restoreConfirm.dialog &&
        restoreConfirm.passwordTyped &&
        !finalPage.includes(SENTINEL_PASS) &&
        !finalPage.includes(SENTINEL_S3_SECRET),
    );

    say(
      'zero unhandled loopback K8s routes across entire D.11 Backups journey',
      fixture.unhandledRoutes.length === 0,
      `unhandled=${JSON.stringify(fixture.unhandledRoutes)}`,
    );

    const failed = assertions.filter((a) => !a.ok);
    exitCode = failed.length === 0 ? 0 : 1;
    console.log(
      `D.11 journey finished: ${assertions.length - failed.length}/${assertions.length} passed, ${failed.length} failed`,
    );
  } catch (err) {
    console.error(`D.11 journey error: ${err?.stack ?? err}`);
    if (ui !== null) {
      results.lastPageText = String((await ui.pageText()) ?? '').slice(0, 4000);
    }
    if (fixture !== null) {
      results.unhandledRoutes = fixture.unhandledRoutes;
    }
    exitCode = 1;
  } finally {
    await app?.close().catch(() => {});
    await stopGroup(group).catch(() => {});
    await fixture?.close().catch(() => {});
    fs.rmSync(busDir, { recursive: true, force: true });
    fs.writeFileSync(path.join(evidence, 'results.json'), `${JSON.stringify(results, null, 2)}\n`);
  }
  process.exit(exitCode);
}

void main();
