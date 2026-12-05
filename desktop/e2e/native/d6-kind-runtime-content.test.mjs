// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// WI-1150 focused offline regression for the runtime-image identity evidence the canonical
// D.6 kind walk now integrates (d6-kind-journey.mjs → d6-kind-runtime-content.mjs). These
// are canonical-side pure regressions over the EXACT production logic — fake cluster reads
// and a bounded fake observer, no app, no WebDriver, no cluster, no network:
// 1. the real passing trace shape (B→A→B, sibling stable) binds requested repo@digest to
//    the independently verified OCI manifest/config targets — the false-green class of the
//    previous 47/47 (content "identity" judged from spec strings alone) cannot pass;
// 2. success is impossible from Deployment.spec.image alone or from an unrelated pod;
// 3. absent, terminating, not-ready and ambiguous observations are distinguished and FAIL.
// PROVENANCE: the expected digests are the curated fixture digests (upstream nginx content
// identities — NOT run-specific ids), embedded below and cross-checked against the staged
// target/wi1150-inputs/expected-nginx-image-identities.json when present ("Verified
// manifest and config blob bytes in each retained OCI archive; runtime observation is
// separate"). The live run is NOT re-run here; the retained receipt is
// target/wi1150-inputs/linux-kind-final.json (54/54, sha256-bound in wi1150-inputs/).
// Run FOCUSED via `bun e2e/native/d6-kind-runtime-content.test.mjs` from desktop/.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import {
  podContentCandidates,
  recordRuntimeContent,
  runtimeContentOf,
  runtimeContentTrail,
  runtimeIdentityMatch,
} from './d6-kind-runtime-content.mjs';

// The curated identity fixture: requested reference → verified OCI manifest + config digests.
const DECLARATION = {
  reference: 'docker.io/library/nginx:1.28-alpine',
  manifest: 'sha256:0dcc88822d45581e65ae329f8be769762bf628d3b2bb7d2a077d4aa5c98b30e3',
  config: 'sha256:dc73b49f5124cf2ee538dfbdfbd121f0b4ccdcb20fea30f3a81bd477c02e2bb5',
};
const PINNED = {
  reference: 'docker.io/library/nginx:1.27-alpine',
  manifest: 'sha256:62223d644fa234c3a1cc785ee14242ec47a77364226f1c811d2f669f96dc2ac8',
  config: 'sha256:6769dc3a703c719c1d2756bda113659be28ae16cf0da58dd5fd823d6b9a050ea',
};
const NS = 'd6-primary';

// A fake observer mirroring the walk's observer.observe semantics: false keeps polling, the
// bound expires into null (never a pass), and every ask name is recorded.
const makeObserve = (tries = 3) => {
  const observe = async (name, fn) => {
    observe.calls.push(name);
    for (let attempt = 0; attempt < tries; attempt += 1) {
      const value = await fn();
      if (value !== false) return value;
    }
    return null;
  };
  observe.calls = [];
  return observe;
};

// A fake cluster: the deployment get answers only the exact named object; the pods read
// records its selector ask and filters by the labels that selector names.
const fakeCluster = ({ deployment, pods }) => {
  const cluster = { asks: [] };
  cluster.readers = {
    getDeployment: async (ns, name) =>
      deployment !== null &&
      deployment.metadata.name === name &&
      deployment.metadata.namespace === ns
        ? { ok: true, value: deployment }
        : { ok: false, error: `deployment not found: ${name}` },
    listPods: async (ns, selector) => {
      cluster.asks.push({ ns, selector });
      const [key, value] = selector.split('=');
      return {
        ok: true,
        value: { items: pods.filter((p) => p.metadata?.labels?.[key] === value) },
      };
    },
  };
  return cluster;
};

const deploymentOf = ({ name, app, image }) => ({
  metadata: { name, namespace: NS, uid: `dep-uid-${name}` },
  spec: {
    selector: { matchLabels: { app } },
    template: { spec: { containers: [{ image }] } },
  },
});

const podOf = ({
  name,
  app,
  phase = 'Running',
  terminating = false,
  ready = true,
  imageID,
  image,
  withStatus = true,
}) => ({
  metadata: {
    name,
    uid: `pod-uid-${name}`,
    labels: { app },
    ...(terminating ? { deletionTimestamp: '2026-12-05T00:00:00Z' } : {}),
  },
  ownerReferences: [{ kind: 'ReplicaSet', name: `rs-${name}` }],
  status: {
    phase,
    ...(withStatus ? { containerStatuses: [{ ready, imageID, image }] } : {}),
  },
});

const imageIDOf = (digest) => `docker.io/library/nginx@${digest}`;

// One checkpoint through the walk's exact wiring: runtimeContentOf over the fake cluster's
// readers, then recordRuntimeContent with the fake observer.
const checkpoint = async (
  cluster,
  { tag, expectedManifest, expectedConfig, workload = 'checkout-api' },
) => {
  const observe = makeObserve();
  const entry = await recordRuntimeContent({
    observe,
    readRuntime: () => runtimeContentOf(cluster.readers, workload, NS),
    expectedManifest,
    expectedConfig,
    tag,
  });
  return { entry, observe };
};

// The REAL passing trace shape, on synthetic pods/uids (never the receipt's run ids): the
// selected workload runs the declaration content before the rollback, the pinned content
// after the verified reconcile, the declaration content after the unpin; the sibling stays
// on the old (pinned-tag) content throughout.
const passingTraceClusters = () => {
  const selected = deploymentOf({
    name: 'checkout-api',
    app: 'checkout-api',
    image: `${DECLARATION.reference}@${DECLARATION.manifest}`,
  });
  const sibling = deploymentOf({
    name: 'checkout-worker',
    app: 'checkout-worker',
    image: PINNED.reference,
  });
  const siblingPod = podOf({
    name: 'worker-old-1',
    app: 'checkout-worker',
    imageID: imageIDOf(PINNED.manifest),
    image: PINNED.reference,
  });
  return {
    selected,
    sibling,
    siblingPod,
    before: fakeCluster({
      deployment: selected,
      pods: [
        podOf({
          name: 'api-b1',
          app: 'checkout-api',
          imageID: imageIDOf(DECLARATION.manifest),
          image: DECLARATION.reference,
        }),
        siblingPod,
      ],
    }),
    pinned: fakeCluster({
      deployment: selected,
      pods: [
        podOf({
          name: 'api-a1',
          app: 'checkout-api',
          imageID: imageIDOf(PINNED.manifest),
          image: `index.docker.io/library/nginx@${PINNED.manifest}`,
        }),
      ],
    }),
    after: fakeCluster({
      deployment: selected,
      pods: [
        podOf({
          name: 'api-b2',
          app: 'checkout-api',
          imageID: imageIDOf(DECLARATION.manifest),
          image: DECLARATION.reference,
        }),
      ],
    }),
    siblingCluster: fakeCluster({ deployment: sibling, pods: [siblingPod] }),
  };
};

const tests = [
  [
    'the real passing trace produces B→A→B and a stable sibling, judged by CRI imageID',
    async () => {
      const t = passingTraceClusters();
      const entries = [];
      const beforeSel = await checkpoint(t.before, {
        tag: 'before-rollback-declaration',
        expectedManifest: DECLARATION.manifest,
        expectedConfig: DECLARATION.config,
      });
      const beforeSib = await checkpoint(t.siblingCluster, {
        tag: 'before-rollback-sibling-old',
        expectedManifest: PINNED.manifest,
        expectedConfig: PINNED.config,
        workload: 'checkout-worker',
      });
      const pinnedSel = await checkpoint(t.pinned, {
        tag: 'pinned-running',
        expectedManifest: PINNED.manifest,
        expectedConfig: PINNED.config,
      });
      const afterSel = await checkpoint(t.after, {
        tag: 'after-unpin-declaration',
        expectedManifest: DECLARATION.manifest,
        expectedConfig: DECLARATION.config,
      });
      const afterSib = await checkpoint(t.siblingCluster, {
        tag: 'after-unpin-sibling-old',
        expectedManifest: PINNED.manifest,
        expectedConfig: PINNED.config,
        workload: 'checkout-worker',
      });
      entries.push(
        beforeSel.entry,
        beforeSib.entry,
        pinnedSel.entry,
        afterSel.entry,
        afterSib.entry,
      );
      for (const entry of entries) {
        assert.ok(entry.observed !== null, `${entry.tag} must observe on the passing trace`);
        assert.equal(
          entry.observed.matchedOn,
          'manifest',
          `${entry.tag} binds the verified MANIFEST digest`,
        );
      }
      assert.equal(beforeSel.entry.observed.pod, 'api-b1');
      assert.equal(pinnedSel.entry.observed.pod, 'api-a1');
      assert.equal(afterSel.entry.observed.pod, 'api-b2');
      assert.equal(beforeSib.entry.observed.pod, 'worker-old-1');
      const verdicts = runtimeContentTrail(entries);
      assert.equal(
        verdicts.bToAToB,
        true,
        'B→A→B must hold: declaration → pin → declaration by CRI imageID',
      );
      assert.equal(verdicts.before, DECLARATION.manifest);
      assert.equal(verdicts.pinned, PINNED.manifest);
      assert.equal(verdicts.after, DECLARATION.manifest);
      assert.equal(
        verdicts.siblingStable,
        true,
        'the sibling stays on the old content at both ends',
      );
      assert.equal(verdicts.siblingBefore, PINNED.manifest);
      assert.equal(verdicts.siblingAfter, PINNED.manifest);
    },
  ],
  [
    'content success can never be marked from Deployment.spec.image alone',
    async () => {
      // The spec carries the CORRECT complete declaration digest — yet the ready pod's CRI
      // imageID is a foreign digest. A correct spec string must stay a non-pass.
      const deployment = deploymentOf({
        name: 'checkout-api',
        app: 'checkout-api',
        image: `${DECLARATION.reference}@${DECLARATION.manifest}`,
      });
      const cluster = fakeCluster({
        deployment,
        pods: [
          podOf({
            name: 'api-forged',
            app: 'checkout-api',
            imageID: imageIDOf(PINNED.manifest),
            image: DECLARATION.reference,
          }),
        ],
      });
      const { entry, observe } = await checkpoint(cluster, {
        tag: 'before-rollback-declaration',
        expectedManifest: DECLARATION.manifest,
        expectedConfig: DECLARATION.config,
      });
      assert.equal(observe.calls[0], 'runtime-content-before-rollback-declaration');
      assert.equal(
        entry.observed,
        null,
        'a spec-string match with a foreign runtime digest must fail, never pass',
      );
    },
  ],
  [
    'an unrelated pod can never satisfy the check, and the pods ask is the Deployment’s own selector',
    async () => {
      const deployment = deploymentOf({
        name: 'checkout-api',
        app: 'checkout-api',
        image: `${DECLARATION.reference}@${DECLARATION.manifest}`,
      });
      // A pod of a DIFFERENT workload carries the exact expected digest — label-scoped out.
      const cluster = fakeCluster({
        deployment,
        pods: [
          podOf({
            name: 'intruder',
            app: 'something-else',
            imageID: imageIDOf(DECLARATION.manifest),
            image: DECLARATION.reference,
          }),
        ],
      });
      const got = await runtimeContentOf(cluster.readers, 'checkout-api', NS);
      assert.deepEqual(
        got,
        { ok: false, none: true },
        'only the deployment’s own selector can answer',
      );
      assert.deepEqual(cluster.asks, [{ ns: NS, selector: 'app=checkout-api' }]);
      const { entry } = await checkpoint(cluster, {
        tag: 'pinned-running',
        expectedManifest: PINNED.manifest,
        expectedConfig: PINNED.config,
      });
      assert.equal(
        entry.observed,
        null,
        'the unrelated pod’s matching digest must never record a success',
      );
    },
  ],
  [
    'absent and ambiguous observations are distinguished — and every one of them fails',
    async () => {
      const deployment = deploymentOf({
        name: 'checkout-api',
        app: 'checkout-api',
        image: `${DECLARATION.reference}@${DECLARATION.manifest}`,
      });
      // No pods at all.
      const empty = await runtimeContentOf(
        fakeCluster({ deployment, pods: [] }).readers,
        'checkout-api',
        NS,
      );
      assert.deepEqual(empty, { ok: false, none: true });
      // The ambiguous pod shapes the check must refuse to observe on.
      const ambiguous = [
        podOf({
          name: 'p-term',
          app: 'checkout-api',
          terminating: true,
          imageID: imageIDOf(DECLARATION.manifest),
        }),
        podOf({
          name: 'p-pend',
          app: 'checkout-api',
          phase: 'Pending',
          imageID: imageIDOf(DECLARATION.manifest),
        }),
        podOf({
          name: 'p-notready',
          app: 'checkout-api',
          ready: false,
          imageID: imageIDOf(DECLARATION.manifest),
        }),
      ];
      for (const pod of ambiguous) {
        const got = await runtimeContentOf(
          fakeCluster({ deployment, pods: [pod] }).readers,
          'checkout-api',
          NS,
        );
        assert.deepEqual(
          got,
          { ok: false, none: true },
          `${pod.metadata.name} must not count as content evidence`,
        );
      }
      // A Running pod with NO containerStatuses surfaces as a candidate but carries NO
      // identity (imageID null): it can never match — recorded observation stays null.
      const noStatus = fakeCluster({
        deployment,
        pods: [podOf({ name: 'p-nostatus', app: 'checkout-api', withStatus: false })],
      });
      const noStatusGot = await runtimeContentOf(noStatus.readers, 'checkout-api', NS);
      assert.equal(noStatusGot.ok, true);
      assert.equal(noStatusGot.pod.imageID, null, 'no containerStatuses means no image identity');
      const noStatusEntry = await checkpoint(noStatus, {
        tag: 'pinned-running',
        expectedManifest: PINNED.manifest,
        expectedConfig: PINNED.config,
      });
      assert.equal(
        noStatusEntry.entry.observed,
        null,
        'identity-less candidates can never record success',
      );
      assert.equal(
        podContentCandidates(undefined).length,
        0,
        'a pods read without items observes nothing',
      );
      // A ready pod whose imageID matches NEITHER verified digest: the ambiguity is visible
      // in the verdict, and the observation can only keep waiting / fail.
      const foreign = await runtimeIdentityMatch(
        'docker.io/library/nginx:latest',
        DECLARATION.manifest,
        DECLARATION.config,
      );
      assert.deepEqual(foreign, { digest: 'docker.io/library/nginx:latest', matchedOn: null });
      const missing = await runtimeIdentityMatch(null, DECLARATION.manifest, DECLARATION.config);
      assert.deepEqual(
        missing,
        { digest: '', matchedOn: null },
        'a pod without an imageID is ambiguous, never evidence',
      );
      const cluster = fakeCluster({
        deployment,
        pods: [
          podOf({
            name: 'api-foreign',
            app: 'checkout-api',
            imageID: 'docker.io/library/nginx:latest',
          }),
        ],
      });
      const { entry } = await checkpoint(cluster, {
        tag: 'after-unpin-declaration',
        expectedManifest: DECLARATION.manifest,
        expectedConfig: DECLARATION.config,
      });
      assert.equal(entry.observed, null, 'a foreign digest must fail the checkpoint');
    },
  ],
  [
    'the corrected fixture independently binds repo@digest to the OCI manifest and CRI config targets',
    async () => {
      for (const identity of [DECLARATION, PINNED]) {
        const onManifest = runtimeIdentityMatch(
          imageIDOf(identity.manifest),
          identity.manifest,
          identity.config,
        );
        assert.equal(
          onManifest.matchedOn,
          'manifest',
          `${identity.reference} binds its verified manifest digest`,
        );
        const onConfig = runtimeIdentityMatch(
          imageIDOf(identity.config),
          identity.manifest,
          identity.config,
        );
        assert.equal(
          onConfig.matchedOn,
          'config',
          `${identity.reference} also binds its verified config digest (recorded as such)`,
        );
        assert.equal(onConfig.digest, identity.config);
      }
      // The receipt's registry→CRI binding shape: requested repo@manifest resolves to the
      // verified config target — never to a spec string.
      const registryToCriConfig = {
        [`docker.io/library/nginx@${DECLARATION.manifest}`]: DECLARATION.config,
        [`docker.io/library/nginx@${PINNED.manifest}`]: PINNED.config,
      };
      assert.equal(
        registryToCriConfig[`docker.io/library/nginx@${DECLARATION.manifest}`],
        DECLARATION.config,
      );
      assert.equal(
        runtimeIdentityMatch(
          imageIDOf(DECLARATION.manifest),
          DECLARATION.manifest,
          registryToCriConfig[`docker.io/library/nginx@${DECLARATION.manifest}`],
        ).matchedOn,
        'manifest',
      );
      // Cross-check the embedded constants against the STAGED curated fixture when present.
      const stagedPath = path.resolve(
        import.meta.dirname,
        '..',
        '..',
        'target',
        'wi1150-inputs',
        'expected-nginx-image-identities.json',
      );
      if (fs.existsSync(stagedPath)) {
        const staged = JSON.parse(fs.readFileSync(stagedPath, 'utf8'));
        for (const identity of [DECLARATION, PINNED]) {
          const match = (staged.images ?? []).find((x) => x.reference === identity.reference);
          assert.ok(match, `the staged fixture carries ${identity.reference}`);
          assert.equal(
            match.manifest,
            identity.manifest,
            `${identity.reference} staged manifest matches`,
          );
          assert.equal(
            match.config,
            identity.config,
            `${identity.reference} staged config matches`,
          );
        }
      }
    },
  ],
  [
    'the canonical walk actually wires the checkpoints: absent pinned or sibling data can never pass the trail',
    async () => {
      // First the pure verdict side: the retained `!== null` shape let two ABSENT entries
      // pass; the integrated logic must fail on absence.
      assert.equal(runtimeContentTrail([]).bToAToB, false, 'an empty trail cannot pass');
      assert.equal(
        runtimeContentTrail([]).siblingStable,
        false,
        'absent sibling observations cannot pass',
      );
      const partial = runtimeContentTrail([
        { tag: 'before-rollback-declaration', observed: { imageIDDigest: DECLARATION.manifest } },
        { tag: 'after-unpin-declaration', observed: { imageIDDigest: DECLARATION.manifest } },
        { tag: 'before-rollback-sibling-old', observed: { imageIDDigest: PINNED.manifest } },
        { tag: 'after-unpin-sibling-old', observed: { imageIDDigest: PINNED.manifest } },
      ]);
      assert.equal(partial.bToAToB, false, 'a missing pinned observation fails the trail');
      const same = runtimeContentTrail([
        { tag: 'before-rollback-declaration', observed: { imageIDDigest: DECLARATION.manifest } },
        { tag: 'pinned-running', observed: { imageIDDigest: DECLARATION.manifest } },
        { tag: 'after-unpin-declaration', observed: { imageIDDigest: DECLARATION.manifest } },
        { tag: 'before-rollback-sibling-old', observed: { imageIDDigest: PINNED.manifest } },
        { tag: 'after-unpin-sibling-old', observed: { imageIDDigest: PINNED.manifest } },
      ]);
      assert.equal(same.bToAToB, false, 'no content change under the pin fails B→A→B');
      // Then the wiring side: the checked-in walk must still carry the five checkpoints,
      // the two trail verdicts, and the verified-identity precondition envs.
      const walk = fs.readFileSync(path.join(import.meta.dirname, 'd6-kind-journey.mjs'), 'utf8');
      for (const tag of [
        'before-rollback-declaration',
        'before-rollback-sibling-old',
        'pinned-running',
        'after-unpin-declaration',
        'after-unpin-sibling-old',
      ]) {
        assert.ok(walk.includes(`tag: '${tag}'`), `the walk must carry the ${tag} checkpoint`);
      }
      assert.ok(
        walk.includes("from './d6-kind-runtime-content.mjs'"),
        'the walk must bind the extracted production logic',
      );
      assert.ok(walk.includes('runtimeContentBA_B'), 'the walk must record the B→A→B verdict');
      assert.ok(
        walk.includes('the runtime content moved B\\u2192A\\u2192B'),
        'the walk must say the B→A→B verdict',
      );
      assert.ok(
        walk.includes('the sibling runtime content stayed on the old content'),
        'the walk must say the sibling verdict',
      );
      for (const env of [
        'WI1141_EXPECTED_MANIFEST_DECLARATION',
        'WI1141_EXPECTED_CONFIG_DECLARATION',
        'WI1141_EXPECTED_MANIFEST_PIN',
        'WI1141_EXPECTED_CONFIG_PIN',
      ]) {
        assert.ok(
          walk.includes(env),
          `the walk must read the verified-identity precondition ${env}`,
        );
      }
    },
  ],
];

let failed = 0;
for (const [name, test] of tests) {
  try {
    await test();
    console.log(`PASS ${name}`);
  } catch (cause) {
    failed += 1;
    console.log(`FAIL ${name} — ${cause.message}`);
  }
}
console.log(`d6 runtime-content regressions: ${tests.length - failed}/${tests.length} passed`);
process.exit(failed > 0 ? 1 : 0);
