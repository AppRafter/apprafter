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

/** The pin annotations' facts off a named per-workload apprafter Application CR: the pin
    reference (complete subject@sha256:digest), its stamp, and the SSA Apply entry that
    carries it (manager / subresource / apiVersion recorded, never the credential bytes). */
export function pinFacts(item) {
  if (!item || typeof item !== 'object') return null;
  const annotations = item.metadata?.annotations ?? {};
  const pin = annotations['apprafter.io/image-pin'] ?? null;
  const stamp = annotations['apprafter.io/image-pinned-at'] ?? null;
  const applyEntries = (item.metadata?.managedFields ?? []).filter((m) => m.operation === 'Apply');
  const annotationApply = applyEntries.find((m) =>
    JSON.stringify(m.fieldsV1 ?? {}).includes('apprafter.io/image-pin'),
  );
  return {
    uid: item.metadata?.uid ?? null,
    resourceVersion: item.metadata?.resourceVersion ?? null,
    pin,
    pinnedAt: stamp,
    completeSubjectDigest: typeof pin === 'string' && /^[^@\s]+@sha256:[0-9a-f]{64}$/.test(pin),
    applyManager: annotationApply?.manager ?? null,
    // '' is the main resource (an annotation apply carries no subresource): recorded, never
    // required non-empty — the field coverage is what the Apply entry must show.
    applySubresource: annotationApply?.subresource ?? '',
    applyApiVersion: annotationApply?.apiVersion ?? null,
    applyFields: annotationApply?.fieldsV1 ?? null,
  };
}
