// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// WI-1139 — bounded observational kubectl over the ONE explicitly supplied fixture
// kubeconfig. This module is the walk's ONLY cluster access: reads only (get / config
// view), every invocation carries explicit --kubeconfig / --context / --request-timeout,
// and the child env DROPS KUBECONFIG so no ambient CLI default can ever answer. Nothing
// here writes, applies, deletes or creates. Results carry parsed facts only — never
// kubeconfig content, never cert/key material; stderr is capped. Imported standalone it
// does nothing.
import { execFile } from 'node:child_process';
import { promisify } from 'node:util';

const execFileP = promisify(execFile);

export const KUBECONFIG_REQUEST_TIMEOUT = '8s';
export const KUBECTL_TIMEOUT_MS = 15_000;

/** One bounded read. Every answer carries the full argv (paths, never file contents) so
    the regression is checkable: the context flag carries the ONE validated kind context —
    a null/omitted context NEVER reaches the child as the literal string "null"; it is
    omitted and the caller's resolved default (main() pins `kind-<cluster>`) governs. */
export async function kubectlRead(
  inputs,
  args,
  { timeoutMs = KUBECTL_TIMEOUT_MS, json = true } = {},
) {
  const childEnv = { ...process.env };
  delete childEnv.KUBECONFIG; // the explicit file is the ONLY source; ambient is dropped
  const argv = ['--kubeconfig', inputs.kubeconfig];
  if (typeof inputs.context === 'string' && inputs.context !== '') {
    argv.push('--context', inputs.context);
  }
  argv.push(`--request-timeout=${KUBECONFIG_REQUEST_TIMEOUT}`, ...args);
  try {
    const { stdout } = await execFileP('kubectl', argv, {
      timeout: timeoutMs,
      maxBuffer: 32 * 1024 * 1024,
      env: childEnv,
    });
    return { ok: true, value: json ? JSON.parse(stdout) : stdout, argv };
  } catch (cause) {
    return {
      ok: false,
      error: String(cause.message ?? cause).slice(0, 500),
      stderr: String(cause.stderr ?? '').slice(0, 500),
      argv,
    };
  }
}

export const isLoopbackServer = (server) => {
  try {
    const url = new URL(server);
    return url.protocol === 'https:' && ['127.0.0.1', 'localhost', '::1'].includes(url.hostname);
  } catch {
    return false;
  }
};

// ── named-resource readers: a namespace-wide empty set is never proof ───────────────────

export const getNamedDeployment = (inputs, namespace, name) =>
  kubectlRead(inputs, [
    'get',
    'deployment',
    name,
    '--namespace',
    namespace,
    '--output',
    'json',
    '--show-managed-fields',
  ]);

export const getNamedApprafterApplication = (inputs, namespace, name) =>
  kubectlRead(inputs, [
    'get',
    'applications.apprafter.io',
    name,
    '--namespace',
    namespace,
    '--output',
    'json',
    '--show-managed-fields',
  ]);

export const getNamedArgoApplication = (inputs, argoNamespace, name) =>
  kubectlRead(inputs, [
    'get',
    'applications.argoproj.io',
    name,
    '--namespace',
    argoNamespace,
    '--output',
    'json',
  ]);

export const listApprafterApplications = (inputs, namespace) =>
  kubectlRead(inputs, [
    'get',
    'applications.apprafter.io',
    '--namespace',
    namespace,
    '--output',
    'json',
  ]);

export const listArgoApplications = (inputs, argoNamespace) =>
  kubectlRead(inputs, [
    'get',
    'applications.argoproj.io',
    '--namespace',
    argoNamespace,
    '--output',
    'json',
  ]);

/** A Deployment's pinned facts, projected small: uid, generation, the container image with
    its complete subject@sha256:digest shape, the restartedAt stamp, the rollout completion,
    and the managedFields entries (SSA evidence). */
export function deploymentFacts(item) {
  if (!item || typeof item !== 'object') return null;
  const spec = item.spec ?? {};
  const status = item.status ?? {};
  const image = spec.template?.spec?.containers?.[0]?.image ?? null;
  return {
    uid: item.metadata?.uid ?? null,
    resourceVersion: item.metadata?.resourceVersion ?? null,
    generation: item.metadata?.generation ?? null,
    image,
    completeSubjectDigest: typeof image === 'string' && /^[^@\s]+@sha256:[0-9a-f]{64}$/.test(image),
    restartedAt:
      spec.template?.metadata?.annotations?.['kubectl.kubernetes.io/restartedAt'] ?? null,
    rolloutComplete:
      Number(status.observedGeneration ?? -1) >= Number(item.metadata?.generation ?? 0) &&
      Number(status.updatedReplicas ?? 0) === Number(spec.replicas ?? 0) &&
      Number(status.readyReplicas ?? 0) === Number(spec.replicas ?? 0),
    managedFields: item.metadata?.managedFields ?? [],
  };
}

/** Two COMPLETE subject@sha256:<64hex> references are the same image when their CANONICAL
    SUBJECTS match — the full registry host AND repository path, not just the digest (an
    unrelated repo serving the same bytes must never pass). The ONLY normalization is the
    known Docker Hub host alias: docker.io and index.docker.io name ONE registry. Anything
    incomplete is never "the same image". */
const DOCKER_HUB_HOSTS = new Set(['docker.io', 'index.docker.io']);
export const canonicalImageRef = (ref) => {
  if (typeof ref !== 'string') return null;
  const m = /^([^@\s]+)@(sha256:[0-9a-f]{64})$/.exec(ref);
  if (m === null) return null;
  const subject = m[1];
  const digest = m[2];
  // A registry host is the FIRST path segment when it looks like one (contains a dot or a
  // port); the repository path is everything after it, kept verbatim.
  const firstSlash = subject.indexOf('/');
  const firstSegment = firstSlash === -1 ? '' : subject.slice(0, firstSlash);
  const hasHost = firstSlash !== -1 && (firstSegment.includes('.') || firstSegment.includes(':'));
  const host = hasHost ? firstSegment : null;
  const path = hasHost ? subject.slice(firstSlash + 1) : subject;
  const canonicalHost = host !== null && DOCKER_HUB_HOSTS.has(host) ? 'index.docker.io' : host;
  return canonicalHost === null ? `${path}@${digest}` : `${canonicalHost}/${path}@${digest}`;
};
export const sameImageRef = (a, b) => {
  const ca = canonicalImageRef(a);
  return ca !== null && ca === canonicalImageRef(b);
};

/** The EXPECTED COMPLETE pin reference: the declaration's own repository carrying the pin
    digest (the product pins the workload's image repository at the asked digest). Null
    unless both parts are complete. Compare through sameImageRef (alias-normalized). */
export const pinRefOf = (declarationImage, pinDigest) => {
  if (
    typeof declarationImage !== 'string' ||
    !/^[^@\s]+@sha256:[0-9a-f]{64}$/.test(declarationImage) ||
    typeof pinDigest !== 'string' ||
    !/^sha256:[0-9a-f]{64}$/.test(pinDigest)
  ) {
    return null;
  }
  return `${declarationImage.replace(/@[^@]+$/, '')}@${pinDigest}`;
};

/** The CR.spec EFFECTIVE declaration image (ApplicationSpec): the CR's own environment
    override arm when it carries one, else the base image — overrides win per key. Null
    when neither names an image. */
export const crEffectiveDeclarationImage = (cr) => {
  const spec = cr?.spec ?? {};
  const env =
    typeof spec.environment === 'string' && spec.environment !== ''
      ? spec.environments?.[spec.environment]
      : undefined;
  const overrideImage = typeof env?.image === 'string' && env.image !== '' ? env.image : null;
  const baseImage =
    typeof spec.base?.image === 'string' && spec.base.image !== '' ? spec.base.image : null;
  return overrideImage ?? baseImage;
};

/** The pin annotations' facts off a named per-workload apprafter Application CR: the pin
    reference (complete subject@sha256:digest), its stamp, and the SSA Apply entry that
    carries it. The owning entry is selected EXACTLY — manager apprafter-cli-pin, operation
    Apply, the PRIMARY resource (no subresource), and the pin annotation's OWN key present
    at fieldsV1['f:metadata']['f:annotations']['f:apprafter.io/image-pin']: a
    stringified-substring match would also answer for f:apprafter.io/image-pinned-at, a
    stray similarly-prefixed key, an exact key under a wrong parent, or an earlier
    unrelated entry masking the true one. When no entry satisfies the full ownership, the
    ownership facts are null and a NEAR-MISS (an Apply touching the exact pin path without
    the exact ownership) is recorded instead — honest absence, never a dressed-up owner. */
export function pinFacts(item) {
  if (!item || typeof item !== 'object') return null;
  const annotations = item.metadata?.annotations ?? {};
  const pin = annotations['apprafter.io/image-pin'] ?? null;
  const stamp = annotations['apprafter.io/image-pinned-at'] ?? null;
  const pinKeyIn = (fieldsV1) => {
    if (fieldsV1 === null || typeof fieldsV1 !== 'object') return false;
    const metadataField = fieldsV1['f:metadata'];
    if (metadataField === null || typeof metadataField !== 'object') return false;
    const annotationsField = metadataField['f:annotations'];
    if (annotationsField === null || typeof annotationsField !== 'object') return false;
    return Object.hasOwn(annotationsField, 'f:apprafter.io/image-pin');
  };
  const managed = item.metadata?.managedFields ?? [];
  const owning = managed.find(
    (m) =>
      m?.operation === 'Apply' &&
      m?.manager === 'apprafter-cli-pin' &&
      (m?.subresource ?? '') === '' &&
      pinKeyIn(m?.fieldsV1),
  );
  const unowned =
    owning === undefined
      ? (managed.find(
          (m) =>
            m?.operation === 'Apply' &&
            pinKeyIn(m?.fieldsV1) &&
            !(m?.manager === 'apprafter-cli-pin' && (m?.subresource ?? '') === ''),
        ) ?? null)
      : null;
  return {
    uid: item.metadata?.uid ?? null,
    resourceVersion: item.metadata?.resourceVersion ?? null,
    pin,
    pinnedAt: stamp,
    completeSubjectDigest: typeof pin === 'string' && /^[^@\s]+@sha256:[0-9a-f]{64}$/.test(pin),
    applyOperation: owning?.operation ?? null,
    applyManager: owning?.manager ?? null,
    // The selected owner's subresource, '' when the entry omits the key (main resource);
    // null ONLY when no owning entry exists — the gate reads that absence as a failure.
    applySubresource: owning === undefined ? null : (owning.subresource ?? ''),
    applyApiVersion: owning?.apiVersion ?? null,
    applyFields: owning?.fieldsV1 ?? null,
    pinFieldPathPresent: owning !== undefined,
    unownedPinPathApply:
      unowned === null
        ? null
        : { manager: unowned.manager ?? null, subresource: unowned.subresource ?? null },
  };
}

/** The pin-survives-reconcile verdict from RAW reads — pure, so the false-green shapes are
    regression-testable. Everything required is OBSERVED, never echoed from inputs:
    - the SAME Argo Application UID as the AFTER-PIN baseline, and a strictly LATER parsed
      reconciledAt than BOTH that baseline AND the pin's own pinnedAt — resourceVersion is
      NEVER an alternative (it moves for reasons that are not a reconcile);
    - the named CR still carries the EXACT expected pin subject@digest (repository kept,
      only the Docker Hub host alias normalized) with the SAME CR uid;
    - the named Deployment still serves the expected complete pin subject with the SAME uid;
    - the CR.spec EFFECTIVE declaration (override arm, else base) OBSERVED equal to the
      supplied declaration image — and thus still different from the pin.
    Returns { held: true, ...observed } | { held: false, pending: true, why } (the real
    resync has not happened yet — keep waiting within the bound) | { held: false,
    failed: true, why } (the reconcile ran and a required fact broke — definitive). */
export function pinHoldVerdict({
  argo,
  argoBaseline,
  cr,
  deployment,
  declarationImage,
  pinDigest,
  pinnedAt,
  crUid,
  depUid,
}) {
  const fail = (why) => ({ held: false, failed: true, why });
  const argoUid = argo?.metadata?.uid ?? null;
  if (argoUid === null || argoUid !== argoBaseline?.uid) {
    return fail(
      `the Argo Application uid changed or is missing (${argoUid} vs baseline ${argoBaseline?.uid ?? null})`,
    );
  }
  const reconciledAt =
    typeof argo?.status?.reconciledAt === 'string' ? argo.status.reconciledAt : null;
  const baselineAt =
    typeof argoBaseline?.reconciledAt === 'string' ? argoBaseline.reconciledAt : null;
  const pinnedMs = typeof pinnedAt === 'string' ? Date.parse(pinnedAt) : Number.NaN;
  const baselineMs = typeof baselineAt === 'string' ? Date.parse(baselineAt) : Number.NaN;
  const reconciledMs = typeof reconciledAt === 'string' ? Date.parse(reconciledAt) : Number.NaN;
  if (
    !Number.isFinite(pinnedMs) ||
    !Number.isFinite(baselineMs) ||
    !Number.isFinite(reconciledMs)
  ) {
    return fail(
      `unparsable clocks (reconciledAt=${reconciledAt}, baseline=${baselineAt}, pinnedAt=${pinnedAt})`,
    );
  }
  const reconciled = reconciledMs > baselineMs && reconciledMs > pinnedMs;
  const expectedPinRef = pinRefOf(declarationImage, pinDigest);
  const facts = pinFacts(cr);
  const depFacts = deploymentFacts(deployment);
  const declaration = crEffectiveDeclarationImage(cr);
  const declarationOk = sameImageRef(declaration, declarationImage);
  const pinOk =
    facts?.pin !== null &&
    facts?.pin !== undefined &&
    facts.completeSubjectDigest === true &&
    sameImageRef(facts.pin, expectedPinRef);
  const crUidOk = facts?.uid !== null && facts?.uid !== undefined && facts.uid === crUid;
  const depOk =
    depFacts?.image !== null &&
    depFacts?.image !== undefined &&
    sameImageRef(depFacts.image, expectedPinRef) &&
    depFacts.uid === depUid;
  if (!reconciled) {
    return {
      held: false,
      pending: true,
      why: `no reconcile past the baseline and the pin yet (reconciledAt=${reconciledAt}, baseline=${baselineAt}, pinnedAt=${pinnedAt})`,
    };
  }
  if (!declarationOk) {
    return fail(
      `the CR.spec effective declaration is not the declaration image (observed: ${declaration ?? 'null'})`,
    );
  }
  if (!pinOk) {
    return fail(
      `the CR no longer carries the expected pin subject@digest (observed: ${facts?.pin ?? 'null'}, expected: ${expectedPinRef ?? 'null'})`,
    );
  }
  if (!crUidOk) {
    return fail(`the pinned CR uid changed (${facts?.uid} vs ${crUid})`);
  }
  if (!depOk) {
    return fail(
      `the Deployment does not serve the expected pin subject with the same uid (image: ${depFacts?.image ?? 'null'}, uid: ${depFacts?.uid} vs ${depUid})`,
    );
  }
  return {
    held: true,
    reconciledAt,
    baselineReconciledAt: baselineAt,
    pinnedAt,
    pin: facts.pin,
    image: depFacts.image,
    declaration,
    uids: { argo: argoUid, cr: facts.uid, deployment: depFacts.uid },
    applyManager: facts.applyManager,
  };
}
