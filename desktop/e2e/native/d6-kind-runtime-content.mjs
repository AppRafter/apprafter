// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// WI-1150 — the runtime-image identity evidence for the canonical D.6 kind walk, extracted
// side-effect-free so the offline regression (d6-kind-runtime-content.test.mjs) can bind the
// EXACT production logic: importing the walk itself is impossible (it runs `await main()`).
// What counts as a content observation:
// - the pod list is read through the Deployment's OWN spec.selector.matchLabels (a real
//   `kubectl get pods --selector` ask) — never by name, image string, or any matching
//   substring, so an unrelated pod can never satisfy the check;
// - only fully READY, non-terminating pods observe: a terminating or not-ready pod is
//   ambiguous, never evidence;
// - the CRI-reported imageID digest must equal the independently verified OCI MANIFEST or
//   CONFIG digest of the expected image; which identity matched is recorded — anything
//   else stays ambiguous and can only keep waiting / fail. Deployment.spec.image alone is
//   never success.
// PROVENANCE: logic and checkpoint placement are the retained WI-1141 passing bytes
// (target/wi1150-inputs/d6-kind-journey.mjs, sha256 in wi1150-inputs/sha256.json; the 54/54
// receipt in wi1150-inputs/linux-kind-final.json). The expected digests come from the
// curated fixture wi1150-inputs/expected-nginx-image-identities.json — manifest and config
// blob bytes verified in each retained OCI archive; the live observation is separate and is
// NOT re-run here. One deliberate correction to the retained bytes: the sibling-stability
// verdict requires PRESENT observations at both ends (the retained `!== null` check on an
// optional-chained read let two ABSENT entries pass), so absent data fails as WI-1150's
// acceptance demands.

/** The pods that may carry content evidence: phase Running, no deletionTimestamp, every
    containerStatuses entry ready. Returns the minimal identity facts per pod. */
export function podContentCandidates(items) {
  return (items ?? [])
    .filter((p) => p.metadata?.deletionTimestamp === undefined && p.status?.phase === 'Running')
    .filter((p) => (p.status?.containerStatuses ?? []).every((c) => c.ready === true))
    .map((p) => ({
      name: p.metadata?.name ?? null,
      uid: p.metadata?.uid ?? null,
      rs: (p.metadata?.ownerReferences ?? []).find((o) => o.kind === 'ReplicaSet')?.name ?? null,
      imageID: p.status?.containerStatuses?.[0]?.imageID ?? null,
      image: p.status?.containerStatuses?.[0]?.image ?? null,
    }));
}

/** The runtime-content read: the named Deployment's own selector drives a real pods read;
    only its ready, non-terminating pods may answer. `readers` = { getDeployment(ns, name),
    listPods(ns, selector) }, both answering the kubectl {ok, value | error} shape. */
export async function runtimeContentOf(readers, workload, ns) {
  const dep = await readers.getDeployment(ns, workload);
  if (!dep.ok) return { ok: false, why: dep.error };
  const matchLabels = dep.value.spec?.selector?.matchLabels ?? {};
  const selector = Object.entries(matchLabels)
    .map(([key, value]) => `${key}=${value}`)
    .join(',');
  if (selector === '') return { ok: false, why: 'deployment carries no selector' };
  const pods = await readers.listPods(ns, selector);
  if (!pods.ok) return { ok: false, why: pods.error };
  const candidates = podContentCandidates(pods.value?.items);
  if (candidates.length === 0) return { ok: false, none: true };
  return { ok: true, pod: candidates[0], all: candidates };
}

/** Which verified identity the CRI-reported imageID carries, if any. Returns the observed
    digest and 'manifest' | 'config' | null — null means absent or ambiguous: the caller can
    only keep waiting / fail, never pass. */
export function runtimeIdentityMatch(imageID, expectedManifest, expectedConfig) {
  const digest =
    String(imageID ?? '')
      .split('@')
      .pop() ?? '';
  const matchedOn =
    digest === expectedManifest ? 'manifest' : digest === expectedConfig ? 'config' : null;
  return { digest, matchedOn };
}

/** One bounded content observation, wired by the walk: `observe(name, fn)` (the walk's
    observer.observe with its own bound) keeps calling fn while it answers false and
    resolves null on timeout; `readRuntime()` answers the runtimeContentOf shape. Returns
    the recorded entry the walk appends to results.stages.runtimeContent — observed is null
    when nothing unambiguous was proven (absent/wrong/ambiguous data can never record a
    success). */
export async function recordRuntimeContent({
  observe,
  readRuntime,
  expectedManifest,
  expectedConfig,
  tag,
}) {
  const observed = await observe(`runtime-content-${tag}`, async () => {
    const got = await readRuntime();
    if (!got.ok || got.pod === undefined) return false;
    const { digest, matchedOn } = runtimeIdentityMatch(
      got.pod.imageID,
      expectedManifest,
      expectedConfig,
    );
    return matchedOn === null
      ? false
      : {
          pod: got.pod.name,
          podUid: got.pod.uid,
          rs: got.pod.rs,
          imageIDDigest: digest,
          matchedOn,
          image: got.pod.image,
        };
  });
  return {
    tag,
    expectedManifest,
    expectedConfig,
    observed: observed !== null ? observed : null,
  };
}

/** The B→A→B trail verdicts over the recorded runtime-content entries. bToAToB holds only
    when the selected workload's CRI digest was OBSERVED equal before the rollback and after
    the unpin and DIFFERENT under the pin; the sibling must be OBSERVED on one stable
    old-content digest at both ends. Absent observations fail — they never default to a
    pass. */
export function runtimeContentTrail(entries) {
  const byTag = Object.fromEntries((entries ?? []).map((e) => [e.tag, e.observed]));
  const before = byTag['before-rollback-declaration'];
  const pinned = byTag['pinned-running'];
  const after = byTag['after-unpin-declaration'];
  const siblingBefore = byTag['before-rollback-sibling-old'];
  const siblingAfter = byTag['after-unpin-sibling-old'];
  const b1 = before?.imageIDDigest ?? null;
  const a = pinned?.imageIDDigest ?? null;
  const b2 = after?.imageIDDigest ?? null;
  const s1 = siblingBefore?.imageIDDigest ?? null;
  const s2 = siblingAfter?.imageIDDigest ?? null;
  return {
    before: b1,
    pinned: a,
    after: b2,
    siblingBefore: s1,
    siblingAfter: s2,
    bToAToB: b1 !== null && a !== null && b2 !== null && b1 === b2 && a !== b1,
    siblingStable: s1 !== null && s1 === s2,
  };
}
