// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// WI-1139 — the fixture contract: explicit fail-closed inputs, the LOCAL kubeconfig
// restriction (location, single named kind context/user, inline generated client
// cert/key + CA only — no exec, no auth-provider, no external files, no proxy, no
// insecure skip), the owned store seed, and the live fixture-identity preflight.
// Validation order is local-first: file facts, then `kubectl config view` over THE
// EXPLICIT file (a local operation), then — only after every contract check held — the
// networked identity reads. Results carry names/booleans/lengths only; never kubeconfig
// content, never key/cert bytes. Imported standalone it does nothing.
import fs from 'node:fs';
import path from 'node:path';
import {
  deploymentFacts,
  getNamedApprafterApplication,
  getNamedDeployment,
  isLoopbackServer,
  kubectlRead,
  listArgoApplications,
  sameImageRef,
} from './d6-kind-kubectl.mjs';
import { onPath } from './native-session.mjs';

const HERE = import.meta.dirname;
const ARTIFACTS_DIR = path.join(HERE, '.artifacts');

const DIGEST = /^sha256:[0-9a-f]{64}$/;
const COMPLETE_IMAGE = /^[^@\s]+@sha256:[0-9a-f]{64}$/;
const NAME_PART = /^[a-z0-9][a-z0-9-]{0,62}$/;

export const FLAG_OF = {
  application: 'application',
  'fixture-root': 'fixtureRoot',
  'cluster-name': 'clusterName',
  kubeconfig: 'kubeconfig',
  context: 'context',
  registration: 'registration',
  'logical-app': 'logicalApp',
  workload: 'workload',
  'sibling-workloads': 'siblingWorkloads',
  'app-namespace': 'appNamespace',
  'declaration-image': 'declarationImage',
  'pin-digest': 'pinDigest',
  'second-registration': 'secondRegistration',
  'second-namespace': 'secondNamespace',
  'second-workload': 'secondWorkload',
  'second-source': 'secondSource',
  'argo-namespace': 'argoNamespace',
};
// The reverse map, for messages only (the lookup above is the direction argv uses).
const DASH_OF = Object.fromEntries(Object.entries(FLAG_OF).map(([flag, key]) => [key, flag]));

export function usage() {
  return `usage: bun e2e/native/d6-kind-journey.mjs
  --application <abs test-build binary>
  --fixture-root <abs 0700 dir UNDER ${ARTIFACTS_DIR}>
  --cluster-name <unique-kind-name>
  --kubeconfig <abs file INSIDE the fixture root, freshly minted by kind>
      (single kind-<cluster-name> context/cluster/user; inline base64 client cert/key + CA
       only; exec / auth-provider / token / external cert files / proxy-url /
       insecure-skip-tls-verify are refused; never the ambient ~/.kube)
  --registration <primary-registration> --logical-app <primary-logical-app>
  --workload <selected-workload> --sibling-workloads <name[,name...]>
  --app-namespace <primary-namespace>
  --declaration-image <complete subject@sha256:... the declaration serves>
  --pin-digest sha256:<64 lowercase hex>      (must differ from the declaration image)
  --second-registration <name> --second-namespace <ns> --second-workload <name>
  --second-source <abs second checkout fixture>
  [--context kind-<cluster-name>] [--argo-namespace argocd] [--preflight-only]
      (--context defaults to the single validated kind-<cluster-name> context; an omitted
       or unknown context never reaches a child process as a literal "null")

All of registration / logical-app / workload / sibling / second-* names and the two
namespaces must be pairwise distinct; the walk refuses conflation. Exits: 0 all verified ·
1 assertion failure or unverified stage · 2 usage · 3 startup/cleanup/tooling · 4 unmet
fixture (nothing launched). The supervisor owns the fixture; the walk never starts a
cluster, never writes through kubectl, never downloads.`;
}

export function parseArgs(argv) {
  const required = [
    'application',
    'fixtureRoot',
    'clusterName',
    'kubeconfig',
    'registration',
    'logicalApp',
    'workload',
    'siblingWorkloads',
    'appNamespace',
    'declarationImage',
    'pinDigest',
    'secondRegistration',
    'secondNamespace',
    'secondWorkload',
    'secondSource',
  ];
  const args = {
    application: null,
    fixtureRoot: null,
    clusterName: null,
    kubeconfig: null,
    context: null,
    registration: null,
    logicalApp: null,
    workload: null,
    siblingWorkloads: null,
    appNamespace: null,
    declarationImage: null,
    pinDigest: null,
    secondRegistration: null,
    secondNamespace: null,
    secondWorkload: null,
    secondSource: null,
    argoNamespace: 'argocd',
    preflightOnly: false,
  };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === '--preflight-only') {
      args.preflightOnly = true;
      continue;
    }
    if (arg === '--help' || arg === '-h') return { help: true };
    let key = null;
    let value = null;
    if (arg.startsWith('--')) {
      const eq = arg.indexOf('=');
      if (eq > 2) {
        key = FLAG_OF[arg.slice(2, eq)] ?? null;
        value = arg.slice(eq + 1);
      } else {
        key = FLAG_OF[arg.slice(2)] ?? null;
        if (key !== null) {
          const next = argv[i + 1];
          if (next !== undefined && !next.startsWith('--')) {
            value = next;
            i += 1;
          }
        }
      }
    }
    if (key === null || value === null || value === '') {
      console.error(`unknown or valueless argument: ${arg}`);
      return null;
    }
    args[key] = value;
  }
  const missing = required.filter((k) => args[k] === null);
  if (missing.length > 0) {
    console.error(
      `missing required arguments: ${missing.map((k) => `--${DASH_OF[k]}`).join(', ')}`,
    );
    return null;
  }
  for (const key of ['application', 'fixtureRoot', 'kubeconfig', 'secondSource']) {
    if (!path.isAbsolute(args[key])) {
      console.error(`--${DASH_OF[key]} must be an absolute path: ${args[key]}`);
      return null;
    }
  }
  const rejects = [
    ['clusterName', NAME_PART, 'a lowercase kind name'],
    ['registration', NAME_PART, 'a lowercase DNS name'],
    ['logicalApp', NAME_PART, 'a lowercase DNS name'],
    ['workload', NAME_PART, 'a lowercase DNS name'],
    ['appNamespace', NAME_PART, 'a lowercase DNS name'],
    ['secondRegistration', NAME_PART, 'a lowercase DNS name'],
    ['secondNamespace', NAME_PART, 'a lowercase DNS name'],
    ['secondWorkload', NAME_PART, 'a lowercase DNS name'],
    ['argoNamespace', NAME_PART, 'a lowercase DNS name'],
  ];
  for (const [key, test, what] of rejects) {
    if (!test.test(args[key])) {
      console.error(`--${DASH_OF[key]} must be ${what}: ${args[key]}`);
      return null;
    }
  }
  args.siblingWorkloadList = args.siblingWorkloads
    .split(',')
    .map((s) => s.trim())
    .filter((s) => s !== '');
  if (
    args.siblingWorkloadList.length === 0 ||
    args.siblingWorkloadList.some((s) => !NAME_PART.test(s))
  ) {
    console.error(
      `--sibling-workloads must be one or more comma-separated lowercase DNS names: ${args.siblingWorkloads}`,
    );
    return null;
  }
  if (!COMPLETE_IMAGE.test(args.declarationImage)) {
    console.error(
      `--declaration-image must be a complete subject@sha256:<64hex> reference: ${args.declarationImage}`,
    );
    return null;
  }
  if (!DIGEST.test(args.pinDigest)) {
    console.error(`--pin-digest must be a canonical sha256 digest: ${args.pinDigest}`);
    return null;
  }
  if (args.declarationImage.endsWith(`@${args.pinDigest}`)) {
    console.error(
      '--pin-digest must differ from the declaration image (a pin of the served image proves nothing)',
    );
    return null;
  }
  // The names the walk must never conflate: fixture identity, registrations, the logical
  // app, workloads (selected, siblings, second) and the namespaces are pairwise distinct.
  const workloadNames = [args.workload, ...args.siblingWorkloadList, args.secondWorkload];
  const nameSet = [
    args.clusterName,
    args.registration,
    args.logicalApp,
    ...workloadNames,
    args.secondRegistration,
  ];
  const duplicate = nameSet.find((name, index) => nameSet.indexOf(name) !== index);
  if (duplicate !== undefined) {
    console.error(
      `fixture/registration/logical-app/workload names must be pairwise distinct; repeated: ${duplicate}`,
    );
    return null;
  }
  const nsSet = [args.appNamespace, args.secondNamespace, args.argoNamespace];
  const duplicateNs = nsSet.find((name, index) => nsSet.indexOf(name) !== index);
  if (duplicateNs !== undefined) {
    console.error(`namespaces must be pairwise distinct; repeated: ${duplicateNs}`);
    return null;
  }
  return args;
}

// ── the LOCAL kubeconfig restriction (runs before any network read) ─────────────────────

const containsForbiddenKey = (node) => {
  if (Array.isArray(node)) return node.some(containsForbiddenKey);
  if (node === null || typeof node !== 'object') return false;
  for (const [key, value] of Object.entries(node)) {
    const lowered = key.toLowerCase();
    if (
      [
        'exec',
        'authprovider',
        'auth-provider',
        'auth-provider-name',
        'token',
        'tokenfile',
        'username',
        'password',
        'proxyurl',
        'proxy-url',
        'impersonate',
        'as',
      ].includes(lowered)
    ) {
      return { key };
    }
    if (
      ['certificate-authority', 'client-certificate', 'client-key'].includes(lowered) &&
      typeof value === 'string' &&
      value !== ''
    ) {
      return { key }; // external FILE refs — the inline *-data twins are the only allowed form
    }
    const nested = containsForbiddenKey(value);
    if (nested !== false) return nested;
  }
  return false;
};

const pemHeaderOf = (base64) => {
  try {
    const decoded = Buffer.from(base64, 'base64').toString('utf8');
    const match = /^-----BEGIN ([A-Z ]+)-----/m.exec(decoded);
    return match === null ? null : { pem: match[1], bytes: decoded.length };
  } catch {
    return null;
  }
};

/** Every local check over the supplied kubeconfig, in order, each recorded. `network`
    marks where the local facts end: nothing past it runs unless all of them held. */
export async function localKubeconfigChecks(inputs) {
  const checks = [];
  const add = (name, ok, detail) => checks.push({ name, ok, detail });
  let stat = null;
  try {
    stat = fs.statSync(inputs.kubeconfig);
  } catch (cause) {
    add('kubeconfig is a readable file', false, cause.message);
    return { ok: false, checks };
  }
  add('kubeconfig is a regular file', stat.isFile(), inputs.kubeconfig);
  let resolved = null;
  let rootReal = null;
  try {
    resolved = fs.realpathSync(inputs.kubeconfig);
    rootReal = fs.realpathSync(inputs.fixtureRoot);
  } catch (cause) {
    add('kubeconfig and fixture root resolve', false, cause.message);
    return { ok: false, checks };
  }
  const insideTree = resolved === rootReal || resolved.startsWith(`${rootReal}${path.sep}`);
  add(
    'kubeconfig lives inside the owned fixture tree (realpath)',
    insideTree,
    `${resolved} under ${rootReal}`,
  );
  const home = process.env.HOME ?? '';
  const underDefault =
    home !== '' &&
    (resolved === path.resolve(home, '.kube', 'config') ||
      resolved.startsWith(`${path.resolve(home, '.kube')}${path.sep}`));
  add('kubeconfig is not the ambient ~/.kube default', !underDefault, resolved);

  // The local structural read: `kubectl config view --raw` over THE EXPLICIT file touches
  // no cluster. --raw is required because the default view REDACTS the cert/key data
  // (the bytes are decoded locally for the PEM-header checks and never recorded).
  const view = await kubectlRead(inputs, ['config', 'view', '--output', 'json', '--raw']);
  add(
    'kubectl config view over the explicit file (local)',
    view.ok,
    view.ok ? 'parsed' : view.error,
  );
  if (!view.ok) return { ok: false, checks };
  const config = view.value;
  const contexts = config.contexts ?? [];
  const clusters = config.clusters ?? [];
  const users = config.users ?? [];
  add('exactly one context', contexts.length === 1, String(contexts.map((c) => c.name)));
  add('exactly one cluster', clusters.length === 1, String(clusters.map((c) => c.name)));
  add('exactly one user', users.length === 1, String(users.map((u) => u.name)));
  const expected = `kind-${inputs.clusterName}`;
  const context = contexts[0];
  const cluster = clusters[0];
  const user = users[0];
  add(`context is named ${expected}`, context?.name === expected, String(context?.name));
  add(`cluster is named ${expected}`, cluster?.name === expected, String(cluster?.name));
  add(
    'the context binds the named cluster and user',
    context?.context?.cluster === expected &&
      typeof context?.context?.user === 'string' &&
      user?.name === context?.context?.user,
    JSON.stringify({ cluster: context?.context?.cluster, user: context?.context?.user }),
  );
  const wanted = inputs.context ?? config['current-context'];
  add(
    'the pinned context is the file\u2019s own single context',
    wanted === expected,
    String(config['current-context']),
  );
  const server = cluster?.cluster?.server;
  add(
    'the cluster server is loopback https',
    typeof server === 'string' && isLoopbackServer(server),
    String(server),
  );
  const forbidden = containsForbiddenKey(config);
  add(
    'no exec / auth-provider / token / basic auth / impersonation / proxy-url',
    forbidden === false,
    forbidden === false ? 'none present' : `found key: ${forbidden.key}`,
  );
  add(
    'no external certificate/key file references (inline *-data only)',
    true,
    'file-form keys with values would have been refused above',
  );
  const caPem =
    cluster?.cluster?.['certificate-authority-data'] !== undefined
      ? pemHeaderOf(cluster.cluster['certificate-authority-data'])
      : null;
  add(
    'inline certificate-authority-data decodes to a CERTIFICATE PEM',
    caPem !== null && caPem.pem === 'CERTIFICATE',
    caPem === null ? 'absent or undecodable' : `${caPem.bytes} bytes`,
  );
  const certPem =
    user?.user?.['client-certificate-data'] !== undefined
      ? pemHeaderOf(user.user['client-certificate-data'])
      : null;
  add(
    'inline client-certificate-data decodes to a CERTIFICATE PEM',
    certPem !== null && certPem.pem === 'CERTIFICATE',
    certPem === null ? 'absent or undecodable' : `${certPem.bytes} bytes`,
  );
  const keyPem =
    user?.user?.['client-key-data'] !== undefined
      ? pemHeaderOf(user.user['client-key-data'])
      : null;
  add(
    'inline client-key-data decodes to a PRIVATE KEY PEM',
    keyPem !== null && /PRIVATE KEY/.test(keyPem.pem),
    keyPem === null ? 'absent or undecodable' : `${keyPem.bytes} bytes`,
  );
  add(
    'no insecure-skip-tls-verify',
    cluster?.cluster?.['insecure-skip-tls-verify'] !== true,
    String(cluster?.cluster?.['insecure-skip-tls-verify'] ?? 'absent'),
  );
  const ok = checks.every((c) => c.ok);
  return { ok, checks, endpoint: ok ? server : null };
}

/** The fixture-root gate: an existing 0700 dir of this uid inside the harness's owned
    .artifacts base. Purely local — it runs before any kubeconfig or network read. */
export function gateFixtureRoot(inputs) {
  const uid = process.getuid();
  const inside = (dir, parent) => dir === parent || dir.startsWith(`${parent}${path.sep}`);
  fs.mkdirSync(ARTIFACTS_DIR, { recursive: true });
  fs.chmodSync(ARTIFACTS_DIR, 0o700);
  const base = fs.realpathSync(ARTIFACTS_DIR);
  const fixtureRoot = fs.realpathSync(inputs.fixtureRoot);
  const stat = fs.statSync(fixtureRoot);
  if (
    !stat.isDirectory() ||
    (stat.mode & 0o777) !== 0o700 ||
    stat.uid !== uid ||
    !inside(fixtureRoot, base)
  ) {
    throw new Error(
      `--fixture-root must be an existing 0700 dir of uid ${uid} inside ${base} (got ${inputs.fixtureRoot})`,
    );
  }
  return fixtureRoot;
}

/** The owned run state: a fresh mkdtemp under the fixture root, every level 0700, store
    files 0600 — the accepted seed shape (config.yaml, the target's config, the per-target
    state carrying kubeconfig_yaml) with the FIXTURE's own kubeconfig text as the only
    endpoint. The evidence dir is OUTSIDE the run root (kept at cleanup; no kubeconfig
    material ever goes there); the run root itself is removed at cleanup. */
export function seedRunState(inputs) {
  const fixtureRoot = gateFixtureRoot(inputs);
  const root = fs.mkdtempSync(path.join(fixtureRoot, 'run-'));
  fs.chmodSync(root, 0o700);
  const store = path.join(root, 'store');
  const data = path.join(root, 'data');
  const kubeconfigText = fs.readFileSync(inputs.kubeconfig, 'utf8');
  for (const dir of [
    store,
    path.join(store, 'targets'),
    path.join(store, 'targets', inputs.target),
    path.join(store, 'state'),
    path.join(store, 'state', inputs.target),
    path.join(store, 'state', inputs.target, '.apprafter'),
    data,
  ]) {
    fs.mkdirSync(dir, { recursive: true });
    fs.chmodSync(dir, 0o700);
  }
  const privateFile = (file, body) => {
    fs.writeFileSync(file, body, { mode: 0o600 });
    fs.chmodSync(file, 0o600); // umask-independent, like the CLI's owner-only writes
  };
  privateFile(path.join(store, 'config.yaml'), `version: 1\nactive_target: ${inputs.target}\n`);
  privateFile(
    path.join(store, 'targets', inputs.target, 'config.yaml'),
    'provider: hetzner-cloud\n',
  );
  const state = {
    hetzner_cloud: {
      server_id: 1,
      server_name: `kind-${inputs.clusterName}`,
      kubeconfig_yaml: kubeconfigText,
    },
  };
  privateFile(
    path.join(store, 'state', inputs.target, '.apprafter', 'state.json'),
    `${JSON.stringify(state, null, 2)}\n`,
  );
  const evidence = fs.mkdtempSync(path.join(ARTIFACTS_DIR, 'wi1139-evidence-'));
  fs.chmodSync(evidence, 0o700);
  return { root, store, data, evidence };
}

/** The preflight: tooling, the LOCAL kubeconfig contract, then the LIVE fixture identity
    reads (kind node, the three namespaces, Argo readable, the primary's named workload
    objects, the second's absence). Every check recorded; any failure refuses with exit 3
    (tooling) or 4 (unmet fixture) and nothing launches. */
export async function preflight(inputs, results) {
  const missing = ['kubectl'].filter((name) => !onPath(name));
  results.fixtureChecks.push({
    name: 'devshell tooling on PATH',
    ok: missing.length === 0,
    detail: missing.length === 0 ? 'kubectl present' : `missing: ${missing.join(', ')}`,
  });
  if (missing.length > 0) {
    return { ok: false, exit: 3, why: `missing devshell tooling on PATH: ${missing.join(', ')}` };
  }

  // The local fixture-root gate runs FIRST (no kubectl, no network, no kubeconfig read).
  try {
    gateFixtureRoot(inputs);
    results.fixtureChecks.push({
      name: 'fixture root is an owned 0700 dir inside the harness base',
      ok: true,
      detail: inputs.fixtureRoot,
    });
  } catch (cause) {
    results.fixtureChecks.push({
      name: 'fixture root is an owned 0700 dir inside the harness base',
      ok: false,
      detail: cause.message,
    });
    return { ok: false, exit: 4, why: cause.message };
  }

  const local = await localKubeconfigChecks(inputs);
  results.fixtureChecks.push(...local.checks);
  results.inputs.kubeconfigChecks = local.checks.map((c) => ({ name: c.name, ok: c.ok }));
  if (!local.ok) {
    return {
      ok: false,
      exit: 4,
      why: 'the supplied kubeconfig does not carry the fixture contract (see fixtureChecks)',
    };
  }
  results.fixtureEndpoint = local.endpoint;

  // ── networked identity reads — only reached when every local check held ──
  const nodes = await kubectlRead(inputs, ['get', 'nodes', '--output', 'json']);
  const nodeNames = nodes.ok ? (nodes.value.items ?? []).map((n) => n.metadata?.name) : [];
  const nodeOk = nodes.ok && nodeNames.includes(`${inputs.clusterName}-control-plane`);
  results.fixtureChecks.push({
    name: `the fixture exposes node ${inputs.clusterName}-control-plane`,
    ok: nodeOk,
    detail: nodes.ok ? JSON.stringify(nodeNames) : nodes.error,
  });
  if (!nodeOk)
    return { ok: false, exit: 4, why: 'the live cluster does not carry the kind node identity' };

  const namespaces = await kubectlRead(inputs, ['get', 'namespaces', '--output', 'json']);
  const nsNames = namespaces.ok ? (namespaces.value.items ?? []).map((n) => n.metadata?.name) : [];
  const wantedNs = [inputs.appNamespace, inputs.secondNamespace, inputs.argoNamespace];
  const nsOk = namespaces.ok && wantedNs.every((ns) => nsNames.includes(ns));
  results.fixtureChecks.push({
    name: `namespaces exist: ${wantedNs.join(', ')}`,
    ok: nsOk,
    detail: namespaces.ok ? JSON.stringify(nsNames) : namespaces.error,
  });
  if (!nsOk)
    return {
      ok: false,
      exit: 4,
      why: 'the walk never creates namespaces; all three fixture namespaces must pre-exist',
    };

  const argoList = await listArgoApplications(inputs, inputs.argoNamespace);
  results.fixtureChecks.push({
    name: `Argo CD Application CRs readable in ${inputs.argoNamespace}`,
    ok: argoList.ok,
    detail: argoList.ok ? `${(argoList.value.items ?? []).length} present` : argoList.error,
  });
  if (!argoList.ok)
    return {
      ok: false,
      exit: 4,
      why: `Argo CD Application CRs are not readable in ${inputs.argoNamespace}`,
    };

  // The PRIMARY is pre-provisioned: its selected workload's Deployment and its per-workload
  // apprafter Application CR must already exist, and its declaration image must match.
  const selected = await getNamedDeployment(inputs, inputs.appNamespace, inputs.workload);
  const selectedFacts = selected.ok ? deploymentFacts(selected.value) : null;
  const selectedOk =
    selected.ok &&
    selectedFacts?.completeSubjectDigest === true &&
    sameImageRef(selectedFacts?.image ?? null, inputs.declarationImage);
  results.fixtureChecks.push({
    name: `primary selected workload ${inputs.workload} serves the declaration image`,
    ok: selectedOk,
    detail: selected.ok
      ? JSON.stringify({ image: selectedFacts?.image, uid: selectedFacts?.uid })
      : selected.error,
  });
  if (!selectedOk)
    return {
      ok: false,
      exit: 4,
      why: `the pre-provisioned ${inputs.workload} Deployment is not serving --declaration-image`,
    };
  for (const sibling of inputs.siblingWorkloadList) {
    const siblingGet = await getNamedDeployment(inputs, inputs.appNamespace, sibling);
    results.fixtureChecks.push({
      name: `primary sibling workload ${sibling} exists`,
      ok: siblingGet.ok,
      detail: siblingGet.ok ? String(siblingGet.value.metadata?.uid) : siblingGet.error,
    });
    if (!siblingGet.ok)
      return { ok: false, exit: 4, why: `the pre-provisioned sibling ${sibling} is missing` };
  }
  const selectedCr = await getNamedApprafterApplication(
    inputs,
    inputs.appNamespace,
    inputs.workload,
  );
  results.fixtureChecks.push({
    name: `the selected workload's apprafter Application CR exists (${inputs.workload})`,
    ok: selectedCr.ok,
    detail: selectedCr.ok ? String(selectedCr.value.metadata?.uid) : selectedCr.error,
  });
  if (!selectedCr.ok)
    return {
      ok: false,
      exit: 4,
      why: `the per-workload apprafter Application CR ${inputs.workload} is missing`,
    };

  // The SECOND registration's ground must be free: its Deployment must not exist yet.
  const secondCollision = await getNamedDeployment(
    inputs,
    inputs.secondNamespace,
    inputs.secondWorkload,
  );
  const secondFree =
    secondCollision.ok === false &&
    /not found/i.test(`${secondCollision.error} ${secondCollision.stderr}`);
  results.fixtureChecks.push({
    name: `second workload ${inputs.secondWorkload} is absent in ${inputs.secondNamespace} (the walk's add owns it)`,
    ok: secondFree,
    detail: secondFree ? 'absent' : `${secondCollision.error} ${secondCollision.stderr}`,
  });
  if (!secondFree)
    return {
      ok: false,
      exit: 4,
      why: `the second workload ${inputs.secondWorkload} already exists; the walk's add cannot own it`,
    };

  const seeded = seedRunState(inputs);
  results.fixtureChecks.push({
    name: 'run state seeded under the fixture root',
    ok: true,
    detail: seeded.root,
  });
  return { ok: true, seeded };
}
