// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// WI-1139 — the D.6 Desktop walk (all eleven Application actions) driven through the
// VISIBLE controls of ONE real test-build WebView, against a SUPERVISOR-PROVISIONED
// disposable kind fixture. Adapted from the accepted native harness (access-journey's
// shapes, approval-bus/session.mjs's group, fixture.mjs's store-seed contract) and the
// prior accepted control patterns (desktop/target/wi1139-prior/, code only). The walk
// never starts a cluster, never downloads, never touches a prod cluster, never injects
// IPC, and never writes through kubectl — observational reads only, over the ONE explicit
// fixture kubeconfig (see d6-kind-contract.mjs for the full fail-closed contract).
//
// SHAPE (everything named, nothing proven by namespace-wide empty sets):
//   The fixture arrives with a PRE-PROVISIONED PRIMARY registration (--registration,
//   logical app --logical-app) over a SELECTED workload (--workload) and SIBLING
//   workloads (--sibling-workloads) in --app-namespace, whose declaration serves
//   --declaration-image (a complete subject@sha256). The walk then:
//     list      the Applications list's reached read carries the primary row.
//     details   the primary's drill-in names the selected AND sibling workloads; the
//               selected workload is picked by its own name button.
//     logs      the selected workload's pod row ask ("Logs <pod>") → the FINITE "Read logs"
//               → the pod's real lines → the finite run closes ITSELF (recorded separately,
//               never the Stop requirement) → the STREAMING "Follow" → its RUNNING
//               "Following — …" state and live lines with their own Stop → that Stop, once.
//     open      "Forward only" → the visible "Ready forward" fieldset's own labelled readonly
//               address input (exact svc/<workload> in the app namespace, http(s) loopback)
//               → REAL HTTP against it while the forward is open → the Open section's own
//               "Stop" → the byStop receipt → the saved address refuses again once closed.
//     restart   ONLY the selected workload: the named CR records apprafter.io/restarted-at
//               AND the Deployment's generation bumps with a COMPLETED ready rollout (SAME
//               uid) while every sibling's restartedAt stays byte-identical.
//     rollback  the supplied --pin-digest (guaranteed different from the declaration) is
//               pinned through the dialog; the named per-workload apprafter Application
//               CR (uid recorded) then carries the pin annotation as a COMPLETE
//               subject@sha256 placed by an SSA Apply managed-fields entry (manager and
//               subresource recorded), and the named Deployment's image is the same
//               complete subject@digest.
//     survive   the pin survives a GENUINE subsequent Argo reconcile: reconciledAt strictly
//               PAST both the AFTER-PIN baseline and the pin itself (same Argo Application
//               uid — resourceVersion is never an alternative), the same exact pin
//               subject@digest on the same CR uid, the Deployment still serving it, and the
//               CR.spec EFFECTIVE declaration OBSERVED still equal to the declaration image
//               — no reconcile, no credit: the stage goes unverified instead.
//     unpin     the named CR's pin annotation is cleared (it demonstrably existed), and
//               the SAME Deployment uid rolls BACK to the declaration image and completes
//               a ready rollout.
//     scaffold  the standalone Scaffold panel generates a manifest into an owned empty
//               folder; the folder's own files are verified on disk.
//     validate  the standalone Validate panel answers about that same folder.
//     add (2nd) the wizard registers a SECOND, independent registration (--second-*)
//               from its own checkout fixture, with the declared-env choice the wizard
//               itself requires made explicit (the picker's own Base card — the fixture's
//               expected name is derived exactly, never a suffix guess); the created
//               registration's OWN detail page is then verified (identity and AppProject
//               from the rendered facts of the exact read — never the toast; an optional
//               coverage receipt, only when positively identified, is acknowledged
//               first), the walk returns through the page's own back control, and the
//               list carries BOTH registrations as DISTINCT rows.
//     remove    ONLY the second registration, with the explicit cascading-data choice:
//               its shown outcome (the receipts/refusal/failure dialog — WI-1143's
//               capture, classified and recorded with the named receipt rows BEFORE any
//               navigation) is evidence in its own right; then its Argo Application CR
//               and its workload Deployment are observed gone (both demonstrably existed
//               first) while the primary's registration, its named Application CRs and
//               every primary workload survive untouched.
//
// Every UI stage stops at its first gap (screenshot + results.json); every mandatory
// cluster observation is bounded and SEPARATELY recorded — a timeout, a skip, or an empty
// set is never a pass: the stage goes onto unverifiedStages and the exit is 1. Exit 0 only
// when every stage and every mandatory observation verified. 2 usage · 3 tooling/startup/
// cleanup · 4 unmet fixture (nothing launched). No credential material (kubeconfig bytes,
// certs, keys) is ever written into results — on success or failure.
//
// Usage: bun e2e/native/d6-kind-journey.mjs --help  (the full input contract is printed).

import fs from 'node:fs';
import path from 'node:path';
import {
  awaitDriverReady,
  fixtureEnv,
  LOCK_FIELD,
  LOCK_SCREEN,
  startAppSession,
  startBusDriverGroup,
  stopGroup,
  waitFor,
  writeBusConf,
} from './approval-bus/session.mjs';
import {
  classifyCreatedReceipt,
  declaredEnvDecision,
  detailReadbackVerdict,
  distinctRowsVerdict,
  proposedRegistrationMatches,
} from './d6-kind-add-readback.mjs';
import { parseArgs, preflight, usage } from './d6-kind-contract.mjs';
import {
  deploymentFacts,
  getNamedApprafterApplication,
  getNamedArgoApplication,
  getNamedDeployment,
  kubectlRead,
  listArgoApplications,
  pinFacts,
  pinHoldVerdict,
  pinRefOf,
  sameImageRef,
} from './d6-kind-kubectl.mjs';
import { classifyRemovalOutcome, receiptRowsOf } from './d6-kind-remove-capture.mjs';
import {
  runtimeContentOf as readRuntimeContentOf,
  recordRuntimeContent as recordContentEntry,
  runtimeContentTrail,
} from './d6-kind-runtime-content.mjs';
import { confirmPlan, makeSayer, makeUi } from './d6-kind-ui.mjs';
import { onPath } from './native-session.mjs';

const PASSWORD = 'apprafter-native-journey-password'; // fixed synthetic fixture password
const LOCK_TITLE_TEXT = 'AppRafter is locked';
const TARGETS_TITLE_TEXT = 'Open a cluster';
const ADDRESS_BOUND = 15_000;
const COLD_START_BOUND = 90_000; // the first WebKitGTK paint under a fresh Xvfb
const READ_BOUND = 120_000; // one live read of a REAL cluster (discovery included)
const EVENTUAL_BOUND = 120_000; // one controller's bounded eventual-state observation
// The post-removal list readback: the live-proven bound (WI-1137 pass) — the cascade spans
// Argo's own cleanup and the list rebuild is slower than any ordinary read. Widening only
// avoids a false failure; the assertion itself still demands second MISSING, primary kept.
const REMOVE_READBACK_BOUND = 420_000;
const RECONCILE_BOUND = 300_000; // Argo's own reconcile cycle (default ~3 min)
const FORWARD_CLOSE_BOUND = 45_000;
const HTTP_TIMEOUT_MS = 5_000;

// ── mandatory-observation machinery: a timeout/skip/empty set is never a pass ───────────

function makeObserver({ results, say }) {
  const observe = async (name, bound, fn) => {
    try {
      const value = await waitFor(fn, bound, name);
      results.stages[name] = { ...(results.stages[name] ?? {}), observed: value };
      say(`${name} (mandatory observation)`, true, JSON.stringify(value).slice(0, 500));
      return value;
    } catch (cause) {
      results.unverifiedStages.push(name);
      say(`${name} (mandatory observation)`, false, `NOT PROVEN — ${cause.message}`);
      return null;
    }
  };
  /** A named get that must EXIST: a refusal is recorded, never folded into "absent". */
  const mustExist = async (name, getter) => {
    const got = await getter();
    if (!got.ok) {
      results.unverifiedStages.push(name);
      say(`${name} (mandatory observation)`, false, `NOT PROVEN — read failed: ${got.error}`);
      return null;
    }
    return got.value;
  };
  /** A named get that must APPEAR within the bound (fresh objects right after an add). */
  const mustAppear = async (name, getter, bound = EVENTUAL_BOUND) => {
    try {
      return await waitFor(
        async () => {
          const got = await getter();
          return got.ok ? got.value : false;
        },
        bound,
        name,
      );
    } catch (cause) {
      results.unverifiedStages.push(name);
      say(
        `${name} (mandatory observation)`,
        false,
        `NOT PROVEN — never appeared: ${cause.message}`,
      );
      return null;
    }
  };
  /** A named get that must be GONE: proven only against a recorded earlier existence. */
  const mustBeGone = async (name, getter, existed) => {
    if (!existed) {
      results.unverifiedStages.push(name);
      say(
        `${name} (mandatory observation)`,
        false,
        'NOT PROVEN — the object was never seen before, so absence proves nothing',
      );
      return false;
    }
    return observe(name, EVENTUAL_BOUND, async () => {
      const got = await getter();
      if (!got.ok && /not found/i.test(`${got.error} ${got.stderr}`)) return { gone: true };
      return false;
    });
  };
  return { observe, mustExist, mustAppear, mustBeGone };
}

// KEYBOARD-PRIMARY operations (supervisor-sanctioned, live-proven at attempt 12): find the
// exact button, send Enter ONCE, and let the stage's own named effect judge the outcome.
// No pointer re-issues, no second activation of an operation whose effect is pending. The
// only permitted re-delivery is when the SEND itself failed ("not focusable" /
// "not interactable") — nothing was activated, so delivering the single activation once
// the control is available again is not a re-issue of a delivered click.
async function clickAct(app, ui, { re, label, effect, finalMs = 60_000, tag, xpath }) {
  const what = tag ?? label;
  const sendOnce = async () => {
    if (xpath !== undefined) {
      const btn = await app.findUsing('xpath', xpath, 15_000);
      return ui.pressElement(btn, what);
    }
    return ui.pressButton(re, what, { timeoutMs: 15_000 });
  };
  try {
    await sendOnce();
  } catch (cause) {
    if (!/not focusable|not interactable/i.test(String(cause?.message ?? cause))) throw cause;
    await waitFor(
      async () => {
        const seen = await ui.probe();
        const b = (seen.buttons ?? []).find(
          (x) =>
            new RegExp(re.source, 'i').test(String(x.label ?? '')) ||
            new RegExp(re.source, 'i').test(String(x.text ?? '')),
        );
        return b && b.disabled === false ? b : false;
      },
      30_000,
      `${what}: control available again`,
    ).catch(() => null);
    await sendOnce();
  }
  await waitFor(effect, finalMs, `${what}: effect after the keyboard activation`);
}

// ── WI-1150 runtime-content checkpoints: the CRI-reported imageID of the READY,
// non-terminating pod of the named workload must equal the independently verified OCI
// manifest/config digest of the expected image — proving different RUNNING content across
// advance → pin → unpin (B→A→B), not just matching spec strings. The pure logic lives in
// d6-kind-runtime-content.mjs so the offline regression binds the exact production bytes.

/** The walk-bound content read: the named Deployment's own selector drives a real
    `kubectl get pods --selector` ask inside the caller's namespace. */
function runtimeContentOf(inputs, workload, ns) {
  return readRuntimeContentOf(
    {
      getDeployment: (n, w) => getNamedDeployment(inputs, n, w),
      listPods: (n, selector) =>
        kubectlRead(inputs, [
          'get',
          'pods',
          '--namespace',
          n,
          '--selector',
          selector,
          '--output',
          'json',
        ]),
    },
    workload,
    ns,
  );
}

async function recordRuntimeContent({
  inputs,
  results,
  observer,
  expectedManifest,
  expectedConfig,
  tag,
  workload = inputs.workload,
  ns = inputs.appNamespace,
}) {
  // PRECONDITION (documented honestly): the expected digests come from the independently
  // verified OCI identities (target/wi1150-inputs/expected-nginx-image-identities.json —
  // manifest and config blob bytes verified in each retained OCI archive), supplied as the
  // WI1141_EXPECTED_* environment at invocation. They are never re-derived from spec
  // strings, and a missing or wrong value can only fail (the observation never matches),
  // never pass. The runtime-reported imageID carries the digest the kubelet resolved
  // (containerd: the manifest digest as named); either the verified MANIFEST or CONFIG
  // digest is accepted and WHICH identity matched is recorded — anything else stays
  // ambiguous and unproven.
  const entry = await recordContentEntry({
    observe: (name, fn) => observer.observe(name, EVENTUAL_BOUND, fn),
    readRuntime: () => runtimeContentOf(inputs, workload, ns),
    expectedManifest,
    expectedConfig,
    tag,
  });
  results.stages.runtimeContent = [...(results.stages.runtimeContent ?? []), entry];
  return entry.observed;
}

// ── launch + unlock (the accepted harness shapes, unchanged) ────────────────────────────

async function stageLaunch({ inputs, results, seeded }) {
  const missing = ['xvfb-run', 'dbus-daemon', 'tauri-driver', 'WebKitWebDriver'].filter(
    (name) => !onPath(name),
  );
  if (missing.length > 0)
    throw new Error(`missing devshell tooling on PATH: ${missing.join(', ')}`);
  fs.mkdirSync('/tmp/opencode', { recursive: true });
  const busDir = fs.mkdtempSync('/tmp/opencode/wi1139-bus-'); // short: unix sockets cannot carry long paths
  fs.chmodSync(busDir, 0o700);
  const runtimeDir = path.join(busDir, 'runtime');
  fs.mkdirSync(runtimeDir, { recursive: true });
  fs.chmodSync(runtimeDir, 0o700);
  const addressFile = path.join(busDir, 'address');
  const busConf = path.join(busDir, 'bus.conf');
  writeBusConf(busDir, busConf);
  const group = await startBusDriverGroup({
    log: path.join(seeded.evidence, 'driver.log'),
    addressFile,
    busConf,
    env: fixtureEnv(
      { root: seeded.root, store: seeded.store, data: seeded.data },
      PASSWORD,
      runtimeDir,
    ),
  });
  results.attempts.push({ mode: 'xvfb+private-dbus+address-file', port: group.port });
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
    'the private bus address file',
  );
  if (!rawAddress.includes(`unix:path=${busDir}`)) {
    throw new Error(`the private bus address is not the owned one under ${busDir}`);
  }
  await awaitDriverReady(group);
  const session = await startAppSession({
    application: inputs.application,
    fixture: { root: seeded.root, store: seeded.store, data: seeded.data },
    password: PASSWORD,
    group,
  });
  results.appPid = session.pid;
  results.appBinary = session.application;
  return { group, session, busDir };
}

async function stageUnlockAndOpenTarget({ app, inputs, results, ui, say, evidence }) {
  const field = await app.find(LOCK_FIELD, COLD_START_BOUND);
  const lockTitle = await app.text(await app.find('h1.lock-title'));
  say(`lock title is ${LOCK_TITLE_TEXT}`, lockTitle === LOCK_TITLE_TEXT, lockTitle);
  if (lockTitle !== LOCK_TITLE_TEXT) throw new Error('unexpected lock screen');
  await app.typeText(field, PASSWORD);
  await app.enterUnlock(field);
  await app.gone(LOCK_SCREEN);
  say('the lock screen is gone after unlock (submitPath=enter)', true, 'enter');
  const targetsTitle = await app.text(await app.find('h1.page-title'));
  say(`Targets title is ${TARGETS_TITLE_TEXT}`, targetsTitle === TARGETS_TITLE_TEXT, targetsTitle);
  const openTab = await app.findUsing(
    'xpath',
    `//button[@aria-label='Open ${inputs.target}']`,
    30_000,
  );
  // Keyboard-primary (single Enter on the exact target control — see clickAct).
  await ui.pressElement(openTab, `Open ${inputs.target}`);
  results.openedAt = Date.now();
  await waitFor(
    async () => {
      const view = await ui.probe();
      results.stages['open-target'] = { view };
      return (view.titles ?? []).includes('Overview');
    },
    READ_BOUND,
    'the target tab\u2019s Overview',
  );
  say('the target tab opened at the Overview', true, inputs.target);
  await app.captureTo(path.join(evidence, 'open-target.png')).catch(() => {});
}

// ── the stages over the pre-provisioned PRIMARY ─────────────────────────────────────────

async function stagePrimaryList({ app, inputs, ui, say, evidence, results }) {
  // The section's own nav entry, activated like every other control: the element's real
  // click, receipt-verified — not a script-dispatched synthetic event.
  await ui.clickButton(/^Applications$/, 'the Applications section\u2019s own nav entry', {
    timeoutMs: 30_000,
  });
  const view = await waitFor(
    async () => {
      const seen = await ui.probe();
      results.stages['primary-list'] = { view: seen };
      const reached = (seen.polling ?? []).some((line) => /^(Polling|Last read)/.test(line));
      return reached && (seen.stateTitles ?? []).length === 0 ? seen : false;
    },
    READ_BOUND,
    'the Applications list\u2019s reached read',
  );
  const primaryRows = (view.rows ?? []).filter((row) => row.includes(inputs.registration));
  say('the list read is reached with no refused panel', true, JSON.stringify(view.polling));
  say(
    `the list carries the primary registration ${inputs.registration}`,
    primaryRows.length === 1,
    JSON.stringify(primaryRows),
  );
  if (primaryRows.length !== 1)
    throw new Error(
      `the primary registration row is not exactly once on the list: ${JSON.stringify(primaryRows)}`,
    );
  say(
    `the primary row names its logical app ${inputs.logicalApp} apart from the registration`,
    primaryRows[0].includes(inputs.logicalApp),
    primaryRows[0].slice(0, 300),
  );
  await app.captureTo(path.join(evidence, 'primary-list.png')).catch(() => {});
}

/** The primary Argo Application CR's identity, discovered ONCE by name/ownership and
    required unambiguous — later stages prove against THIS named object. */
async function discoverArgoRegistration({ inputs, results, say, registration }) {
  const list = await listArgoApplications(inputs, inputs.argoNamespace);
  if (!list.ok) throw new Error(`the Argo Application list is unreadable: ${list.error}`);
  const candidates = (list.value.items ?? []).filter((item) => {
    const meta = JSON.stringify({
      name: item.metadata?.name ?? null,
      labels: item.metadata?.labels ?? {},
      annotations: item.metadata?.annotations ?? {},
    });
    return item.metadata?.name === registration || meta.includes(`"${registration}"`);
  });
  results.stages['argo-discovery'] = {
    ...(results.stages['argo-discovery'] ?? {}),
    [registration]: candidates.map((c) => ({ name: c.metadata?.name, uid: c.metadata?.uid })),
  };
  if (candidates.length !== 1) {
    throw new Error(
      `the registration ${registration} does not map to exactly one Argo Application CR (${candidates.length} candidates)`,
    );
  }
  const argo = candidates[0];
  const named = await getNamedArgoApplication(inputs, inputs.argoNamespace, argo.metadata.name);
  if (!named.ok) throw new Error(`the named Argo Application CR is unreadable: ${named.error}`);
  const value = {
    name: named.value.metadata?.name,
    uid: named.value.metadata?.uid,
    reconciledAt: named.value.status?.reconciledAt ?? null,
    resourceVersion: named.value.metadata?.resourceVersion ?? null,
    syncStatus: named.value.status?.sync?.status ?? null,
  };
  results.stages['argo-discovery'] = {
    ...(results.stages['argo-discovery'] ?? {}),
    [`${registration}-named`]: value,
  };
  say(
    `the registration ${registration} rides the named Argo Application CR ${value.name}`,
    true,
    JSON.stringify({ uid: value.uid, reconciledAt: value.reconciledAt }),
  );
  return value;
}

async function stageDetails({ app, inputs, ui, say, evidence, results }) {
  await ui.clickButton(
    new RegExp(`^${inputs.registration.replaceAll('$', '\\$')}$`),
    'the primary registration\u2019s row button',
    { timeoutMs: 30_000, unique: true },
  );
  const view = await waitFor(
    async () => {
      const seen = await ui.probe();
      results.stages.details = { view: seen };
      const text = JSON.stringify(seen);
      return (seen.titles ?? []).some((t) => t.includes(inputs.registration)) &&
        text.includes(inputs.workload) &&
        inputs.siblingWorkloadList.every((s) => text.includes(s))
        ? seen
        : false;
    },
    READ_BOUND,
    'the primary\u2019s drill-in with selected and sibling workloads',
  );
  // The real pick asks are `Read <name>` (the captured drill-in probe; both spellings stay
  // name-specific), and the picked state is the workload-named pod SELECTOR — a <select>
  // whose options include `All pods in <workload>` — or the disabled chosen button.
  const workloadAskText = (name) => [name, `Read ${name}`];
  const workloadButtons = (view.buttons ?? []).filter((b) =>
    [inputs.workload, ...inputs.siblingWorkloadList].some((n) =>
      workloadAskText(n).includes(b.text),
    ),
  );
  say(
    'the drill-in carries its own pick buttons for the selected and sibling workloads',
    workloadButtons.length === 1 + inputs.siblingWorkloadList.length,
    JSON.stringify(workloadButtons.map((b) => b.text)),
  );
  // The selected workload is picked by its own button — the page's one pick path.
  const pick = workloadButtons.find((b) => workloadAskText(inputs.workload).includes(b.text));
  if (pick === undefined) throw new Error('the selected workload\u2019s pick button is missing');
  const pickNode = await app.findUsing(
    'xpath',
    `//button[normalize-space()='Read ${inputs.workload}']`,
    20_000,
  );
  // KEYBOARD was the primary activation (single Enter on the exact control); the named
  // picked-state observation is the only judge — no second send, no pointer re-issue.
  await ui.pressElement(pickNode, `pick ${inputs.workload}`);
  const pickedIn = (seen) => {
    const bySelect = (seen.selects ?? []).some((s) =>
      (s.options ?? []).some((o) => o === `All pods in ${inputs.workload}`),
    );
    const byButton = (seen.buttons ?? []).find(
      (b) => workloadAskText(inputs.workload).includes(b.text) && b.disabled === true,
    );
    return bySelect || byButton !== undefined ? { picked: true, bySelect } : undefined;
  };
  await waitFor(
    async () => {
      const seen = await ui.probe();
      results.stages.details = { ...(results.stages.details ?? {}), pickedView: seen };
      return pickedIn(seen) !== undefined;
    },
    60_000,
    'the selected workload\u2019s picked state after the keyboard pick',
  );
  say(
    `the selected workload ${inputs.workload} is the page\u2019s pick`,
    true,
    'the workload-named pod selector ("All pods in …") is present = chosen',
  );
  await app.captureTo(path.join(evidence, 'details.png')).catch(() => {});
}

async function stageLogs({ app, inputs, ui, say, evidence, results }) {
  const view = await ui.probe();
  // The SELECTED workload's own pods only: a sibling's or a stranger's ask proves nothing.
  const podAsks = (view.buttons ?? []).filter((b) => b.text.startsWith('Logs '));
  const podAsk = podAsks.find(
    (b) => b.text === `Logs ${inputs.workload}` || b.text.startsWith(`Logs ${inputs.workload}-`),
  );
  if (podAsk === undefined) {
    throw new Error(
      `no Logs ask for the selected workload ${inputs.workload} (seen: ${JSON.stringify(podAsks.map((b) => b.text))})`,
    );
  }
  results.stages.logs = { podAsk: podAsk.text };
  await ui.clickButton(
    new RegExp(`^${podAsk.text.replaceAll('$', '\\$')}$`),
    'the pod row\u2019s own Logs ask',
    { unique: true },
  );
  // The finite read first, recorded SEPARATELY — it is NOT the owned follow→Stop
  // requirement: "Read recent logs once" delivers the pod's lines and closes its own run
  // when complete (a finite run auto-closes and can never prove a Stop). Read-only run
  // control: ONE keyboard activation; the lines judge decides.
  await clickAct(app, ui, {
    re: /^Read logs$/,
    label: 'Read logs',
    effect: async () => {
      const out = await ui.dom(
        `const section = [...document.querySelectorAll('section')].find((s) => [...s.querySelectorAll('h2')].some((h) => (h.textContent ?? '').trim() === 'Logs'));
         const list = section?.querySelector('ul[aria-label="Log output"]') ?? null;
         if (list === null) return JSON.stringify({ present: false, count: 0 });
         return JSON.stringify({ present: true, count: list.children.length, head: (list.textContent ?? '').slice(0, 400) });`,
      );
      const parsed = out === null ? null : JSON.parse(out);
      results.stages.logs = { ...(results.stages.logs ?? {}), output: parsed };
      return parsed !== null && parsed.present === true && parsed.count > 0 ? parsed : false;
    },
    finalMs: READ_BOUND,
    tag: 'the finite log read',
  });
  const lines = results.stages.logs.output;
  say(
    'the finite read served the selected pod\u2019s lines',
    true,
    `${lines.count} lines — ${String(lines.head).slice(0, 120)}`,
  );
  await app.captureTo(path.join(evidence, 'logs-finite.png')).catch(() => {});
  const finiteClosed = await waitFor(
    async () => {
      const seen = await ui.probe();
      const stops = (seen.buttons ?? []).filter((b) => /^Stop$/.test(b.text));
      results.stages.logs.finiteStopButtons = stops.length;
      return stops.length === 0;
    },
    FORWARD_CLOSE_BOUND,
    'the finite run\u2019s own close (no Stop remains)',
  );
  results.stages.logs.finite = { lines: lines.count, autoClosed: finiteClosed !== null };
  say(
    'the finite run closed itself when complete (recorded separately, not the Stop requirement)',
    finiteClosed !== null,
    'no Stop remains',
  );

  // ── the D.6 owned follow→Stop requirement: a LIVE follow run with its own Stop,
  // stopped explicitly through that Stop. The follow ask's identity is the section's own
  // Asking line, read only while RUNNING — then it can only be the follow ask's own (it
  // must name the SELECTED workload; the form's pod is unset, so the pick resolves the pod).
  const followLive = async () => {
    const seen = await ui.probe();
    const stops = (seen.buttons ?? []).filter((b) => /^Stop$/.test(b.text));
    const out = await ui.dom(
      `const section = [...document.querySelectorAll('section')].find((s) => [...s.querySelectorAll('h2')].some((h) => (h.textContent ?? '').trim() === 'Logs'));
       const list = section?.querySelector('ul[aria-label="Log output"]') ?? null;
       if (list === null) return JSON.stringify({ present: false, count: 0 });
       return JSON.stringify({ present: true, count: list.children.length, head: (list.textContent ?? '').slice(0, 400) });`,
    );
    const parsed = out === null ? null : JSON.parse(out);
    results.stages.logs.follow = {
      ...(results.stages.logs.follow ?? {}),
      output: parsed,
      liveStops: stops.length,
    };
    return stops.length > 0 && parsed !== null && parsed.present === true && parsed.count > 0
      ? { stops: stops.length, lines: parsed.count }
      : false;
  };
  await clickAct(app, ui, {
    re: /^Follow$/,
    label: 'Follow',
    effect: followLive,
    finalMs: READ_BOUND,
    tag: 'the live follow run',
  });
  await ui.state(
    'logs-following',
    (t) => t.includes('Following — new lines appear as they are written'),
    { scope: 'page', timeoutMs: 20_000 },
  );
  say(
    'the log follow is RUNNING in the Logs section',
    true,
    'Following — new lines appear as they are written. Press Stop to end it.',
  );
  const asking = await ui.state(
    'logs-asking',
    (t) => t.includes(`Asking: app logs · workload ${inputs.workload}`),
    { scope: 'page', timeoutMs: 20_000 },
  );
  say(
    'the running follow\u2019s ask names the selected workload',
    asking.includes(`workload ${inputs.workload}`),
    `Asking: app logs · workload ${inputs.workload}`,
  );
  const followReady = await waitFor(
    followLive,
    READ_BOUND,
    'the live follow run\u2019s lines and its own Stop',
  );
  say(
    'the RUNNING follow streams the selected pod\u2019s real lines',
    true,
    `${followReady.lines} lines with ${followReady.stops} own Stop`,
  );
  await app.captureTo(path.join(evidence, 'logs-follow.png')).catch(() => {});
  // The Stop of THIS run — clicked ONCE; the section's Stop disappearing is the judge. The
  // byStop sentence is recorded when the build renders it; the binding stop proof is the
  // located-then-gone Stop (an auto-closed run would never have offered the Stop at all).
  await clickAct(app, ui, {
    re: /^Stop$/,
    label: 'Stop',
    effect: async () => {
      const seen = await ui.probe();
      const stops = (seen.buttons ?? []).filter((b) => /^Stop$/.test(b.text));
      results.stages.logs.follow = {
        ...(results.stages.logs.follow ?? {}),
        stopsAfterStopClick: stops.length,
      };
      return stops.length === 0;
    },
    finalMs: FORWARD_CLOSE_BOUND,
    tag: 'the live follow run\u2019s stop',
  });
  const followStopped = await waitFor(
    async () => {
      const seen = await ui.probe();
      const stops = (seen.buttons ?? []).filter((b) => /^Stop$/.test(b.text));
      results.stages.logs.follow = {
        ...(results.stages.logs.follow ?? {}),
        stopsAfterStopClick: stops.length,
      };
      return stops.length === 0;
    },
    FORWARD_CLOSE_BOUND,
    'the live follow run\u2019s Stop to end it',
  );
  const byStopSaid = ((await ui.pageText()) ?? '').includes(
    'The log stream ended when you pressed Stop.',
  );
  results.stages.logs.byStopReceipt = byStopSaid;
  say(
    'the live follow run stopped through its own Stop (it is gone)',
    followStopped !== null,
    `stop gone${byStopSaid ? '; byStop receipt rendered' : ''}`,
  );
  await app.captureTo(path.join(evidence, 'logs-stopped.png')).catch(() => {});
}

const fetchWithTimeout = (url, timeoutMs = HTTP_TIMEOUT_MS) =>
  fetch(url, { signal: AbortSignal.timeout(timeoutMs), redirect: 'manual' })
    .then(async (res) => {
      const body = await res.text().catch(() => '');
      return { ok: true, status: res.status, bytes: body.length };
    })
    .catch((cause) => ({
      ok: false,
      error: String(cause.cause?.code ?? cause.message ?? cause).slice(0, 120),
    }));

async function stageForward({ app, inputs, ui, say, evidence, results }) {
  // The READY fact is the visible "Ready forward" fieldset's own labelled readonly input —
  // read input.value (AppOpenPanel's Ready), never a URL fished out of the fieldset's text.
  // The fieldset's own status line must name EXACTLY this forward: svc/<workload> in
  // <app-namespace> for <workload>.
  const readyAddressEffect = async () => {
    const out = await ui.dom(
      `const fs = document.querySelector('fieldset[aria-label="Ready forward"]');
       if (fs === null || fs.offsetParent === null) return null;
       const status = (fs.querySelector('p[role="status"]')?.textContent ?? '').trim();
       const address = fs.querySelector('input')?.value ?? '';
       return JSON.stringify({ status, address });`,
    );
    const parsed = out === null || out === '' ? null : JSON.parse(out);
    results.stages['forward-open'] = { ...(results.stages['forward-open'] ?? {}), ready: parsed };
    if (parsed === null) return false;
    const statusOk =
      parsed.status.includes(`svc/${inputs.workload}`) &&
      parsed.status.includes(`namespace ${inputs.appNamespace}`) &&
      parsed.status.includes(`(workload ${inputs.workload},`);
    const addressOk = /^https?:\/\/(127\.0\.0\.1|localhost|\[::1\])[:/]/.test(parsed.address ?? '');
    return statusOk && addressOk ? parsed : false;
  };
  await clickAct(app, ui, {
    re: /^Forward only$/,
    label: 'Forward only',
    effect: readyAddressEffect,
    finalMs: EVENTUAL_BOUND,
    tag: 'the no-browser forward ask',
  });
  const ready = await waitFor(
    readyAddressEffect,
    EVENTUAL_BOUND,
    'the Ready forward fieldset naming exactly this service with a loopback address',
  );
  say(
    'the forward\u2019s Ready field names exactly this target\u2019s service and serves a loopback address',
    true,
    `${ready.status} → ${ready.address}`,
  );
  // REAL HTTP while the forward is open — an empty refusal or a dead socket is no pass.
  const http = await waitFor(
    async () => {
      const attempt = await fetchWithTimeout(ready.address);
      results.stages['forward-open'] = { ...(results.stages['forward-open'] ?? {}), http: attempt };
      return attempt.ok && attempt.bytes > 0 ? attempt : false;
    },
    FORWARD_CLOSE_BOUND,
    'real HTTP through the owned forward',
  );
  say(
    'the forward serves REAL HTTP while open',
    true,
    `status ${http.status}, ${http.bytes} bytes from ${ready.address}`,
  );
  await app.captureTo(path.join(evidence, 'forward-open.png')).catch(() => {});
  // The Stop of THIS forward — ONE keyboard activation; the Stop button disappearing is
  // the gate. The binding "no longer serving" proof is the saved-address refusal probe
  // below; the banner sentence is recorded when the build renders it, never a gate.
  await clickAct(app, ui, {
    re: /^Stop$/,
    label: 'Stop',
    effect: async () => {
      const seen = await ui.probe();
      return !(seen.buttons ?? []).some((b) => b.text === 'Stop');
    },
    finalMs: FORWARD_CLOSE_BOUND,
    tag: 'the forward\u2019s own stop',
  });
  const closed = await waitFor(
    async () => {
      const seen = await ui.probe();
      const stopGone = !(seen.buttons ?? []).some((b) => b.text === 'Stop' || b.label === 'Stop');
      const said = (seen.stateTexts ?? []).some((t) => t.includes('no longer served'));
      results.stages['forward-closed'] = { stopGone, said };
      return stopGone;
    },
    FORWARD_CLOSE_BOUND,
    'the forward\u2019s owned stop',
  );
  const refused = await waitFor(
    async () => {
      const attempt = await fetchWithTimeout(ready.address);
      results.stages['forward-closed'] = {
        ...(results.stages['forward-closed'] ?? {}),
        probe: attempt,
      };
      return attempt.ok === false ? attempt : false;
    },
    FORWARD_CLOSE_BOUND,
    'the saved endpoint to refuse connections again',
  );
  say(
    'the forward is owned-closed and the saved endpoint refuses again',
    closed && refused.ok === false,
    `${closed ? 'UI closed' : 'UI stop unfinished'}; probe after close: ${JSON.stringify(refused).slice(0, 120)}`,
  );
}

async function stageRestartSelected({ app, inputs, ui, say, evidence, results, observer }) {
  const baseline = {};
  const selectedBefore = await observer.mustExist('restart-selected-before', () =>
    getNamedDeployment(inputs, inputs.appNamespace, inputs.workload),
  );
  if (selectedBefore !== null) {
    baseline[inputs.workload] = deploymentFacts(selectedBefore);
    results.stages.restart = { before: baseline[inputs.workload] };
  }
  for (const sibling of inputs.siblingWorkloadList) {
    const got = await observer.mustExist(`restart-sibling-before-${sibling}`, () =>
      getNamedDeployment(inputs, inputs.appNamespace, sibling),
    );
    if (got !== null) baseline[sibling] = deploymentFacts(got);
  }
  // ONLY the selected workload: the bundle ask would touch the siblings, so it is refused.
  const selectedAsk = await ui
    .waitButton(/^Restart this workload…$/, 'the selected workload\u2019s restart ask', {
      timeoutMs: 8_000,
    })
    .then(
      () => true,
      () => false,
    );
  if (!selectedAsk) {
    throw new Error(
      'the section offers no selected-workload ask; the bundle ask would touch the siblings and is refused',
    );
  }
  // FRESH-PANEL prechecks before the operation: (a) no other panel is open; (b) the named
  // Deployment's restartedAt is STILL the recorded baseline — nothing pending, nothing
  // already written.
  const preDialogOpen = await ui.dom(
    `return !!([...document.querySelectorAll('[role="dialog"],[role="alertdialog"]')].filter((e) => e.offsetParent !== null).length);`,
  );
  if (preDialogOpen === true) {
    throw new Error('a panel is already open before the restart ask — not a fresh panel');
  }
  const preDep = await getNamedDeployment(inputs, inputs.appNamespace, inputs.workload);
  if (preDep.ok) {
    const preFacts = deploymentFacts(preDep.value);
    const before = results.stages.restart.before ?? {};
    if (before.restartedAt !== undefined && preFacts.restartedAt !== before.restartedAt) {
      throw new Error(
        `the selected workload's restartedAt already changed before the ask (${before.restartedAt} -> ${preFacts.restartedAt}) — not a fresh panel`,
      );
    }
    results.stages.restart.freshPrecheck = {
      restartedAtUnchanged: true,
      restartedAt: preFacts.restartedAt,
      uid: preFacts.uid,
    };
  }
  await clickAct(app, ui, {
    re: /^Restart this workload…$/,
    label: 'Restart this workload…',
    effect: () =>
      ui.state(
        'restart-review',
        (t) => t.includes('Preparing the restart review') || t.includes('Restart workloads'),
        { scope: 'dialog', timeoutMs: 15_000 },
      ),
    finalMs: 90_000,
    tag: 'the selected workload\u2019s restart ask',
  });
  const confirmed = await confirmPlan(app, ui, {
    confirmLabel: 'Restart workloads',
    password: PASSWORD,
  });
  results.stages.restart = {
    ...(results.stages.restart ?? {}),
    confirm: confirmed,
    preview: confirmed.previewText,
  };
  await ui.state('restart-receipt', (t) => t.includes('requested roll is not a finished rollout'), {
    scope: 'dialog',
    timeoutMs: 60_000,
  });
  say(
    'the restart receipt speaks acceptance, not a finished rollout',
    true,
    'a requested roll is not a finished rollout',
  );
  await app.captureTo(path.join(evidence, 'restart-receipts.png')).catch(() => {});
  await ui.clickButton(/^Check status$/, 'the receipts\u2019 check status');
  // ACCEPTANCE: the product's restart records `apprafter.io/restarted-at` on the
  // workload's Application CR (the review names it explicitly) and rolls the Deployment by
  // generation — the pod-template annotation the original observation demanded is never
  // written. The real records: generation bump + COMPLETED rollout + SAME Deployment uid,
  // plus the named CR's restarted-at record.
  const accepted = await observer.observe('restart-selected-accepted', EVENTUAL_BOUND, async () => {
    const after = await getNamedDeployment(inputs, inputs.appNamespace, inputs.workload);
    if (!after.ok) return false;
    const facts = deploymentFacts(after.value);
    const before = baseline[inputs.workload];
    const generationBump =
      before !== undefined &&
      Number(facts.generation) > Number(before.generation) &&
      facts.rolloutComplete === true &&
      facts.uid === before.uid;
    const cr = await getNamedApprafterApplication(inputs, inputs.appNamespace, inputs.workload);
    let crRestartRecord = null;
    if (cr.ok) {
      const annotations = cr.value.metadata?.annotations ?? {};
      const key = Object.keys(annotations).find((k) => /restarted-at/i.test(k));
      crRestartRecord = key === undefined ? null : { key, value: annotations[key] };
    }
    return generationBump && crRestartRecord !== null
      ? {
          generation: facts.generation,
          uid: facts.uid,
          rolloutComplete: facts.rolloutComplete,
          crRestartRecord,
        }
      : false;
  });
  const siblingsUntouched = await observer.observe(
    'restart-siblings-untouched',
    EVENTUAL_BOUND,
    async () => {
      const checked = {};
      for (const sibling of inputs.siblingWorkloadList) {
        const after = await getNamedDeployment(inputs, inputs.appNamespace, sibling);
        if (!after.ok) return false;
        const facts = deploymentFacts(after.value);
        const before = baseline[sibling];
        if (
          before === undefined ||
          facts.restartedAt !== before.restartedAt ||
          facts.uid !== before.uid
        ) {
          return false;
        }
        checked[sibling] = facts.restartedAt;
      }
      return { siblings: checked };
    },
  );
  // ROLLOUT: the selected workload's own controller completion, kept apart from acceptance.
  const rolled = await observer.observe('restart-selected-rollout', EVENTUAL_BOUND, async () => {
    const after = await getNamedDeployment(inputs, inputs.appNamespace, inputs.workload);
    if (!after.ok) return false;
    const facts = deploymentFacts(after.value);
    return facts.rolloutComplete && facts.uid === baseline[inputs.workload]?.uid
      ? { generation: facts.generation, image: facts.image }
      : false;
  });
  results.stages.restart = {
    ...(results.stages.restart ?? {}),
    accepted: accepted !== null,
    siblingsUntouched: siblingsUntouched !== null,
    rolled: rolled !== null,
  };
  // The status modal from "Check status" must be closed before the next operation — its
  // inert backdrop blocks every background control.
  await ui.closePanel();
}

// ── pin / survive / unpin — the named-object evidence ───────────────────────────────────

async function stageRollbackPin({
  app,
  inputs,
  ui,
  say,
  evidence,
  results,
  observer,
  primaryArgo,
}) {
  const crBefore = await observer.mustExist('pin-cr-before', () =>
    getNamedApprafterApplication(inputs, inputs.appNamespace, inputs.workload),
  );
  const crFacts = crBefore !== null ? pinFacts(crBefore) : null;
  const deploymentBefore = await observer.mustExist('pin-deployment-before', () =>
    getNamedDeployment(inputs, inputs.appNamespace, inputs.workload),
  );
  const depFacts = deploymentBefore !== null ? deploymentFacts(deploymentBefore) : null;
  if (depFacts !== null && !sameImageRef(depFacts.image, inputs.declarationImage)) {
    throw new Error(
      `the selected workload no longer serves the declaration image: ${depFacts.image} vs ${inputs.declarationImage}`,
    );
  }
  results.stages.pin = { crBefore: crFacts, deploymentBefore: depFacts, argo: primaryArgo };
  // WI-1150 runtime-content checkpoints (BEFORE the rollback): the selected workload must
  // be RUNNING the declaration's OCI content, and the sibling the old content — judged by
  // the CRI-reported imageID, not spec strings.
  await recordRuntimeContent({
    inputs,
    results,
    observer,
    tag: 'before-rollback-declaration',
    expectedManifest: process.env.WI1141_EXPECTED_MANIFEST_DECLARATION,
    expectedConfig: process.env.WI1141_EXPECTED_CONFIG_DECLARATION,
  });
  await recordRuntimeContent({
    inputs,
    results,
    observer,
    tag: 'before-rollback-sibling-old',
    expectedManifest: process.env.WI1141_EXPECTED_MANIFEST_PIN,
    expectedConfig: process.env.WI1141_EXPECTED_CONFIG_PIN,
    workload: inputs.siblingWorkloadList[0],
  });
  await clickAct(app, ui, {
    re: /^Roll back…$/,
    label: 'Roll back…',
    effect: () =>
      ui.state('rollback-dialog', (t) => t.includes('Roll back'), {
        scope: 'dialog',
        timeoutMs: 15_000,
      }),
    finalMs: 45_000,
    tag: 'the rollback section\u2019s dialog',
  });
  // The scope choice is a REAL form radio: roll back THIS workload only.
  await ui.checkChoice(`Workload ${inputs.workload}`, 'radio');
  await ui.checkChoice('A specific revision or image digest', 'radio');
  await ui.typeInto(/Revision or digest/i, inputs.pinDigest, 'the digest field');
  await clickAct(app, ui, {
    re: /^Review rollback$/,
    label: 'Review rollback',
    effect: () =>
      ui.state(
        'rollback-prepare',
        (t) => t.includes('Preparing the rollback review') || t.includes('Roll back'),
        { scope: 'dialog', timeoutMs: 15_000 },
      ),
    finalMs: 60_000,
    tag: 'the rollback review',
  });
  const confirmed = await confirmPlan(app, ui, { confirmLabel: 'Roll back', password: PASSWORD });
  results.stages.pin = {
    ...(results.stages.pin ?? {}),
    confirm: confirmed,
    preview: confirmed.previewText,
  };
  await ui.state('pin-receipt', (t) => t.includes('was placed.'), {
    scope: 'dialog',
    timeoutMs: 60_000,
  });
  say(
    'the rollback receipt speaks the placed pin (the sparse apply\u2019s acceptance)',
    true,
    `The pin of workload ${inputs.workload} (${inputs.pinDigest}) was placed.`,
  );
  await app.captureTo(path.join(evidence, 'pin-receipt.png')).catch(() => {});
  await ui.clickButton(/^Check status$/, 'the pin receipt\u2019s check status');
  // Close the pin receipt's status modal before the reconcile wait / unpin stage — its
  // inert backdrop blocks every background control.
  await ui.closePanel();
  // The pin-applied observation: the EXACT expected pin subject@digest (the declaration's
  // own repository at --pin-digest, registry alias normalized), placed by the product's
  // own SSA identity — manager apprafter-cli-pin, operation Apply, the pin annotation's
  // ACTUAL field path (f:apprafter.io/image-pin) on the PRIMARY resource (no subresource),
  // on the SAME named CR uid proven before the ask. The image gate: the named Deployment
  // serves that same complete pin subject with the SAME uid.
  const expectedPinRef = pinRefOf(inputs.declarationImage, inputs.pinDigest);
  const pinPlaced = await observer.observe('pin-applied-on-named-cr', EVENTUAL_BOUND, async () => {
    const after = await getNamedApprafterApplication(inputs, inputs.appNamespace, inputs.workload);
    if (!after.ok) return false;
    const facts = pinFacts(after.value);
    const ssaOk =
      facts.applyManager === 'apprafter-cli-pin' &&
      facts.applyOperation === 'Apply' &&
      facts.applySubresource === '' &&
      facts.pinFieldPathPresent === true;
    return facts.pin !== null &&
      facts.completeSubjectDigest &&
      sameImageRef(facts.pin, expectedPinRef) &&
      ssaOk &&
      facts.uid === crFacts?.uid
      ? facts
      : false;
  });
  // The NAMED Deployment: its image is the same complete subject@digest, uid unchanged.
  const imageApplied = await observer.observe(
    'pin-image-on-named-deployment',
    EVENTUAL_BOUND,
    async () => {
      const after = await getNamedDeployment(inputs, inputs.appNamespace, inputs.workload);
      if (!after.ok) return false;
      const facts = deploymentFacts(after.value);
      return facts.image !== null &&
        facts.completeSubjectDigest &&
        sameImageRef(facts.image, expectedPinRef) &&
        facts.uid === depFacts?.uid
        ? { image: facts.image, uid: facts.uid }
        : false;
    },
  );
  // The reconcile BASELINE is captured AFTER the pin exists — a pre-pin reconcile must
  // never count toward the hold. The named Argo Application CR's own uid + reconciledAt now.
  const argoAfterPin = await observer.mustExist('argo-after-pin-baseline', () =>
    getNamedArgoApplication(inputs, inputs.argoNamespace, primaryArgo.name),
  );
  const argoBaseline =
    argoAfterPin !== null
      ? {
          uid: argoAfterPin.metadata?.uid ?? null,
          reconciledAt: argoAfterPin.status?.reconciledAt ?? null,
        }
      : null;
  results.stages.pin = {
    ...(results.stages.pin ?? {}),
    pinPlaced: pinPlaced !== null ? pinPlaced : null,
    imageApplied: imageApplied !== null,
    argoBaseline,
  };
  return {
    crFacts,
    depFacts,
    pinFactsObserved: pinPlaced,
    expectedPinRef,
    argoBaseline,
  };
}

/** The pin must survive a GENUINE subsequent reconcile of the registration's Argo
    Application CR: an AFTER-PIN baseline (never the pre-restart discovery) and a strictly
    later PARSED reconciledAt — resourceVersion is never an alternative — with the same
    Argo uid, the same exact pin subject@digest on the same CR uid, the named Deployment
    serving the same complete pin subject with the same uid, and the CR.spec EFFECTIVE
    declaration OBSERVED still equal to the declaration image (still different from the
    pin). No reconcile in the bound means the stage is UNVERIFIED — never a pass. */
async function stagePinSurvivesReconcile({
  inputs,
  results,
  say,
  observer,
  primaryArgo,
  pinContext,
}) {
  const { pinFactsObserved: pinned, argoBaseline, expectedPinRef, crFacts, depFacts } = pinContext;
  if (pinned === null || argoBaseline === null || expectedPinRef === null) {
    results.unverifiedStages.push('pin-survives-reconcile');
    say(
      'pin-survives-reconcile (mandatory observation)',
      false,
      'skipped: the pin or its AFTER-PIN Argo baseline was never proven',
    );
    return false;
  }
  if (
    typeof argoBaseline.reconciledAt !== 'string' ||
    Number.isNaN(Date.parse(argoBaseline.reconciledAt))
  ) {
    results.unverifiedStages.push('pin-survives-reconcile');
    say(
      'pin-survives-reconcile (mandatory observation)',
      false,
      `skipped: the after-pin baseline carries no parsable reconciledAt (${JSON.stringify(argoBaseline)})`,
    );
    return false;
  }
  const pinnedAt = typeof pinned === 'object' && pinned !== null ? pinned.pinnedAt : null;
  const survived = await observer.observe('pin-survives-reconcile', RECONCILE_BOUND, async () => {
    const argo = await getNamedArgoApplication(inputs, inputs.argoNamespace, primaryArgo.name);
    if (!argo.ok) return false; // a failed read is never a verdict — keep waiting in the bound
    const cr = await getNamedApprafterApplication(inputs, inputs.appNamespace, inputs.workload);
    if (!cr.ok) return false;
    const dep = await getNamedDeployment(inputs, inputs.appNamespace, inputs.workload);
    if (!dep.ok) return false;
    const verdict = pinHoldVerdict({
      argo: argo.value,
      argoBaseline,
      cr: cr.value,
      deployment: dep.value,
      declarationImage: inputs.declarationImage,
      pinDigest: inputs.pinDigest,
      pinnedAt,
      crUid: crFacts?.uid ?? null,
      depUid: depFacts?.uid ?? null,
    });
    results.stages['pin-survives-reconcile'] = {
      ...(results.stages['pin-survives-reconcile'] ?? {}),
      lastVerdict: verdict,
    };
    // PENDING (the real resync has not happened yet) keeps the wait running; a held or a
    // DEFINITIVE failure resolves the observation either way — a timeout is unverified.
    return verdict.held === true || verdict.failed === true ? verdict : false;
  });
  if (survived !== null && survived?.held === true) {
    say(
      'the pin survived a GENUINE later reconcile (strictly later reconciledAt, same uids, same exact pin, declaration observed intact)',
      true,
      JSON.stringify(survived).slice(0, 400),
    );
    return true;
  }
  if (survived !== null && survived?.failed === true) {
    // The reconcile DID run and the hold broke: a real finding, named as failed.
    results.unverifiedStages.push('pin-survived-verdict');
    say(
      'pin-survived-verdict (mandatory observation)',
      false,
      `the reconcile ran and the hold FAILED: ${JSON.stringify(survived).slice(0, 400)}`,
    );
    return false;
  }
  return false; // timeout while pending — the observer already recorded the unverified stage
}

async function stageUnpin({ app, inputs, ui, say, evidence, results, observer, pinContext }) {
  const { depFacts, pinFactsObserved } = pinContext;
  // WI-1150 runtime-content checkpoint (AFTER pin + the verified later reconcile): the
  // selected workload must now be RUNNING the pinned OCI content.
  await recordRuntimeContent({
    inputs,
    results,
    observer,
    tag: 'pinned-running',
    expectedManifest: process.env.WI1141_EXPECTED_MANIFEST_PIN,
    expectedConfig: process.env.WI1141_EXPECTED_CONFIG_PIN,
  });
  await clickAct(app, ui, {
    re: /^Review the pin…$/,
    label: 'Review the pin…',
    effect: () =>
      ui.state(
        'unpin-prepare',
        (t) => t.includes('Preparing the unpin review') || t.includes('Release the pin'),
        { scope: 'dialog', timeoutMs: 15_000 },
      ),
    finalMs: 60_000,
    tag: 'the pin review ask',
  });
  const confirmed = await confirmPlan(app, ui, {
    confirmLabel: 'Release the pin',
    password: PASSWORD,
  });
  results.stages.unpin = { confirm: confirmed, preview: confirmed.previewText };
  await ui.state(
    'unpin-receipt',
    (t) => t.includes('Unpin receipt') || t.includes('Check status'),
    { scope: 'dialog', timeoutMs: 60_000 },
  );
  say('the unpin receipt is shown', true, 'Unpin receipt');
  await app.captureTo(path.join(evidence, 'unpin-receipt.png')).catch(() => {});
  await ui.clickButton(/^Check status$/, 'the unpin receipt\u2019s check status');
  // Close the unpin receipt's status modal before the scaffold/validate doors — its inert
  // backdrop blocks every background control.
  await ui.closePanel();
  // RELEASE: the pin demonstrably existed (the placed receipt's own facts) and the SAME
  // named CR no longer carries it — the CR itself is not deleted, so absence is no proof.
  const existed =
    pinFactsObserved !== null &&
    pinFactsObserved?.pin !== null &&
    pinFactsObserved?.pin !== undefined;
  const released = await observer.observe('unpin-cleared-on-named-cr', EVENTUAL_BOUND, async () => {
    const after = await getNamedApprafterApplication(inputs, inputs.appNamespace, inputs.workload);
    if (!after.ok) return false;
    const facts = pinFacts(after.value);
    return existed && facts.pin === null && facts.uid === pinFactsObserved.uid
      ? { uid: facts.uid, pinCleared: true }
      : false;
  });
  if (!existed) {
    results.unverifiedStages.push('unpin-cleared-on-named-cr');
    say(
      'unpin-cleared-on-named-cr (mandatory observation)',
      false,
      'skipped: the pin was never proven placed on the named CR',
    );
  }
  // ROLLBACK: the SAME Deployment uid serves the declaration image again, ready. Registry
  // spelling is normalized (docker.io / index.docker.io name the same registry): the
  // COMPLETE subject@sha256 digest is the identity.
  const rolledBack = await observer.observe(
    'unpin-rolled-back-to-declaration',
    EVENTUAL_BOUND,
    async () => {
      const after = await getNamedDeployment(inputs, inputs.appNamespace, inputs.workload);
      if (!after.ok) return false;
      const facts = deploymentFacts(after.value);
      return sameImageRef(facts.image, inputs.declarationImage) &&
        facts.rolloutComplete &&
        depFacts !== null &&
        facts.uid === depFacts.uid
        ? { image: facts.image, uid: facts.uid, generation: facts.generation }
        : false;
    },
  );
  results.stages.unpin = {
    ...(results.stages.unpin ?? {}),
    released: released !== null && released !== false,
    rolledBack: rolledBack !== null,
  };
  // WI-1150 runtime-content checkpoints (AFTER unpin): back on the declaration's content;
  // the sibling unchanged on the old content. The trail then proves B→A→B: different
  // RUNNING content across advance → pin → unpin, judged by CRI imageID.
  await recordRuntimeContent({
    inputs,
    results,
    observer,
    tag: 'after-unpin-declaration',
    expectedManifest: process.env.WI1141_EXPECTED_MANIFEST_DECLARATION,
    expectedConfig: process.env.WI1141_EXPECTED_CONFIG_DECLARATION,
  });
  await recordRuntimeContent({
    inputs,
    results,
    observer,
    tag: 'after-unpin-sibling-old',
    expectedManifest: process.env.WI1141_EXPECTED_MANIFEST_PIN,
    expectedConfig: process.env.WI1141_EXPECTED_CONFIG_PIN,
    workload: inputs.siblingWorkloadList[0],
  });
  {
    const verdicts = runtimeContentTrail(results.stages.runtimeContent ?? []);
    results.stages.runtimeContentBA_B = {
      before: verdicts.before,
      pinned: verdicts.pinned,
      after: verdicts.after,
      bToAToB: verdicts.bToAToB,
    };
    say(
      'the runtime content moved B\u2192A\u2192B (declaration \u2192 pin \u2192 declaration), judged by CRI imageID',
      verdicts.bToAToB,
      JSON.stringify({
        before: verdicts.before,
        pinned: verdicts.pinned,
        after: verdicts.after,
      }),
    );
    say(
      'the sibling runtime content stayed on the old content across the whole flow',
      verdicts.siblingStable,
      JSON.stringify({ before: verdicts.siblingBefore, after: verdicts.siblingAfter }),
    );
  }
}

// ── scaffold / validate — the local doors ───────────────────────────────────────────────

async function stageScaffold({ app, ui, say, evidence, results, seeded }) {
  const folder = path.join(seeded.root, `scaffold-${Date.now()}`);
  fs.mkdirSync(folder, { recursive: true });
  fs.chmodSync(folder, 0o700);
  results.stages.scaffold = { folder };
  const scaffoldDialogEffect = () =>
    ui.state('scaffold-dialog', (t) => t.includes('Scaffold'), {
      scope: 'dialog',
      timeoutMs: 15_000,
    });
  await clickAct(app, ui, {
    re: /^Scaffold project(?:…|\.\.\.)?$/i,
    label: 'Scaffold project…',
    effect: scaffoldDialogEffect,
    finalMs: 45_000,
    tag: 'the standalone Scaffold door',
  });
  await ui.typeInto(/folder|directory|project/i, folder, 'the scaffold folder field');
  const scaffoldDetectionEffect = () =>
    ui.state('scaffold-detection', (t) => /\bruntime\b/i.test(t) && /\bnamespace\b/i.test(t), {
      scope: 'dialog',
      timeoutMs: 15_000,
    });
  await clickAct(app, ui, {
    re: /^(?:Detect runtimes?|Inspect(?: folder| project)?|Read (?:folder|project))$/i,
    label: 'Detect runtimes',
    xpath: `//button[contains(normalize-space(.), 'Detect') or contains(normalize-space(.), 'Inspect') or contains(normalize-space(.), 'Read folder') or contains(normalize-space(.), 'Read project')]`,
    effect: scaffoldDetectionEffect,
    finalMs: READ_BOUND,
    tag: 'the runtime detection',
  });
  // The REAL form choice (live-proven): for an empty folder the runtime list is a MANUAL
  // choice — no radio is auto-selected and "Review the manifest" stays unfocusable until
  // one is picked. The fixture checkout's own declared runtime is Bun; parameterized here
  // once, never a run-specific id.
  const scaffoldRuntime = 'Bun';
  await ui.checkChoice(scaffoldRuntime, 'radio');
  // The scaffolded project's own declared facts, read from the form it was generated
  // from — the concrete name/namespace the later validate verdict must roster. Read
  // here, BEFORE the review dialog replaces this form.
  const appName = await ui.fieldValue(
    /Application name/i,
    'the scaffolded application\u2019s name',
    10_000,
  );
  const appNamespace = await ui.fieldValue(/Namespace/i, 'the scaffolded namespace', 10_000);
  results.stages.scaffold.application = { appName, appNamespace };
  const scaffoldReviewEffect = async () => {
    // The effect of "Review" is the confirm dialog's own submit button appearing.
    const raw = await ui.dom(
      `const d = [...document.querySelectorAll('[role="dialog"],[role="alertdialog"]')].filter((e) => e.offsetParent !== null).at(-1);
       const b = [...(d?.querySelectorAll('button[type="submit"]') ?? [])].filter((e) => e.offsetParent !== null);
       return b.length > 0 ? 'submit-present' : 'no';`,
    );
    return raw === 'submit-present' ? raw : false;
  };
  await clickAct(app, ui, {
    re: /^(?:Review(?: the)?(?: manifest| scaffold| changes)?|Review (?:creation|replacement))(?:…|\.\.\.)?$/i,
    label: 'Review manifest',
    xpath: `//button[contains(normalize-space(.), 'Review') and (contains(normalize-space(.), 'manifest') or contains(normalize-space(.), 'scaffold') or contains(normalize-space(.), 'creation'))]`,
    effect: scaffoldReviewEffect,
    finalMs: 45_000,
    tag: 'the scaffold review',
  });
  const confirmed = await confirmPlan(app, ui, {
    confirmLabel: 'Generate manifest',
    password: PASSWORD,
    timeoutMs: 60_000,
  });
  results.stages.scaffold.confirm = confirmed;
  results.stages.scaffold.preview = confirmed.previewText;
  await ui.state(
    'scaffold-receipt',
    (t) => /created|replaced|generated|manifest (?:was )?written|written/i.test(t),
    { scope: 'dialog', timeoutMs: 60_000 },
  );
  await ui.closePanel();
  const files = fs.readdirSync(folder, { recursive: true });
  const manifest = files.find((f) => String(f).endsWith('Application.cue')) ?? null;
  results.stages.scaffold.files = files;
  results.stages.scaffold.manifest = manifest;
  say(
    'the scaffold wrote the project\u2019s own files into the owned folder',
    files.length > 0 && manifest !== null,
    JSON.stringify({ files: files.slice(0, 12), manifest }),
  );
  if (manifest === null) throw new Error('the scaffold generated no apprafter/Application.cue');
  await app.captureTo(path.join(evidence, 'scaffold.png')).catch(() => {});
  return { folder, files, manifest, appName, appNamespace };
}

async function stageValidate({ app, ui, say, evidence, results }, scaffolded) {
  const { folder, manifest, appName, appNamespace } = scaffolded;
  const validateDialogEffect = () =>
    ui.state('validate-dialog', (t) => t.includes('Validate manifest'), {
      scope: 'dialog',
      timeoutMs: 15_000,
    });
  await clickAct(app, ui, {
    re: /^Validate manifest(?:…|\.\.\.)?$/i,
    label: 'Validate manifest…',
    effect: validateDialogEffect,
    finalMs: 45_000,
    tag: 'the standalone Validate door',
  });
  await ui.typeInto(/folder|directory|\.cue|package/i, folder, 'the validate folder field');
  const validateVerdictEffect = () =>
    ui.state(
      'validate-verdict',
      (t) =>
        /^Valid — \d+ workloads?$/m.test(t) ||
        t.includes('Valid — the bundle declares no workloads') ||
        /^Not valid — \d+ finding/m.test(t) ||
        t.includes('Nothing manifest-like here') ||
        t.includes('The selection could not be evaluated') ||
        t.includes('cue is missing'),
      { scope: 'dialog', timeoutMs: 15_000 },
    );
  await clickAct(app, ui, {
    re: /^Validate$/,
    label: 'Validate',
    effect: validateVerdictEffect,
    finalMs: READ_BOUND,
    tag: 'the validate ask',
  });
  // The verdict gate accepts ONLY the typed arms' own headline words — never a generic
  // heading or an error panel. Every non-valid arm is a distinct, recorded failure.
  const outcome = await ui.state(
    'validate-verdict',
    (t) =>
      /^Valid — \d+ workloads?$/m.test(t) ||
      t.includes('Valid — the bundle declares no workloads') ||
      /^Not valid — \d+ finding/m.test(t) ||
      t.includes('Nothing manifest-like here') ||
      t.includes('The selection could not be evaluated') ||
      t.includes('cue is missing'),
    { scope: 'dialog', timeoutMs: READ_BOUND },
  );
  const headline =
    /^Valid — \d+ workloads?$/m.exec(outcome)?.[0] ??
    (outcome.includes('Valid — the bundle declares no workloads')
      ? 'Valid — the bundle declares no workloads'
      : null);
  if (headline === null) {
    throw new Error(
      `the validate verdict is not a valid answer for the scaffolded project: ${outcome.slice(-400)}`,
    );
  }
  // The scope line must name the EXPECTED generated file, and the verdict's roster must
  // carry the recorded run-unique application name in its namespace — together that binds
  // the verdict to THIS scaffolded project (live-proven: the dialog does not echo the
  // absolute folder path; the literal-path boolean stays recorded, not gating).
  const scopeLine = /^Evaluated \d+ files? — .*: (.*)\.$/m.exec(outcome)?.[0] ?? null;
  const namesExpectedFile = typeof scopeLine === 'string' && scopeLine.includes('Application.cue');
  const namesThisFolder = outcome.includes(folder);
  // The freshly scaffolded project declares exactly its own application: the roster must
  // carry its recorded name (the honest zero would mean the scaffold declared nothing).
  const rosterHasApplication = outcome.includes(appName);
  const rosterNamespace =
    appName === '' || appNamespace === '' ? null : outcome.includes(appNamespace);
  const boundByIdentity =
    namesExpectedFile &&
    rosterHasApplication &&
    (rosterNamespace === null || rosterNamespace === true);
  results.stages.validate = {
    headline,
    scopeLine,
    rosterHasApplication,
    namesThisFolder,
    boundByIdentity,
    expected: { manifest, appName, appNamespace },
  };
  say(
    `the validate verdict is the concrete valid one for the scaffolded project (${headline})`,
    true,
    headline,
  );
  say(
    `the evaluated scope names the scaffold's own generated file (${manifest})`,
    namesExpectedFile,
    scopeLine ?? 'no scope line',
  );
  say(
    'the verdict is bound to THIS scaffolded project by its run-unique identity (generated file + roster name in namespace; the dialog does not echo the absolute path)',
    boundByIdentity,
    JSON.stringify({
      namesThisFolder,
      rosterHasApplication,
      rosterNamespace,
      appName,
      appNamespace,
    }),
  );
  say(
    `the roster carries the scaffolded application ${appName}${appNamespace === '' ? '' : ` in ${appNamespace}`}`,
    appName !== '' &&
      rosterHasApplication &&
      (rosterNamespace === null || rosterNamespace === true),
    JSON.stringify({ appName, appNamespace, rosterHasApplication, rosterNamespace }),
  );
  await app.captureTo(path.join(evidence, 'validate.png')).catch(() => {});
  await ui.closePanel();
}

// ── the SECOND registration: wizard add, then the only remove, with pruning observed ────

async function stageAddSecond({ app, inputs, ui, say, evidence, results }) {
  await clickAct(app, ui, {
    re: /^Add application$/,
    label: 'Add application',
    effect: () =>
      ui.state('second-wizard', (t) => t.includes(`Add application to ${inputs.target}`), {
        scope: 'dialog',
        timeoutMs: 15_000,
      }),
    finalMs: 45_000,
    tag: 'the add wizard\u2019s own door',
  });
  await ui.checkChoice('Local checkout', 'radio');
  const checkoutField = await ui.typeInto(
    /checkout directory/i,
    inputs.secondSource,
    'the second checkout field',
  );
  // The field-leave fires the wizard's own inspection read: a real Tab out of the field.
  await app.query('POST', `/element/${checkoutField}/value`, { text: '\uE004' });
  await ui.state(
    'second-inspection',
    (t) => /\bruntime\b|\bnamespace\b|workload|no-git|unrunnable/i.test(t),
    { scope: 'dialog', timeoutMs: READ_BOUND },
  );
  await ui.checkChoice('Skip the check', 'radio');
  await clickAct(app, ui, {
    re: /^Continue$/,
    label: 'Continue',
    effect: async () => {
      // The registration step's namespace field appearing is Continue's own effect.
      const out = await ui.dom(
        `const d = [...document.querySelectorAll('[role="dialog"],[role="alertdialog"]')].filter((e) => e.offsetParent !== null).at(-1) ?? document;
         const i = [...d.querySelectorAll('input:not([type=radio]):not([type=checkbox]):not([type=hidden])')].filter((e) => e.offsetParent !== null).find((i) => /namespace/i.test([i.getAttribute('aria-label'), i.placeholder, ...[...(i.labels ?? [])].map((l) => l.innerText)].join(' ')));
         return i ? 'ns-field-present' : 'no';`,
      );
      return out === 'ns-field-present' ? out : false;
    },
    finalMs: 45_000,
    tag: 'the source step\u2019s continue',
  });
  const observedNamespace = await ui.fieldValue(/namespace/i, 'the registration namespace field');
  say(
    `the observed destination namespace is ${inputs.secondNamespace}`,
    observedNamespace === inputs.secondNamespace,
    observedNamespace,
  );
  if (observedNamespace !== inputs.secondNamespace) {
    throw new Error(
      `the wizard's observed namespace is ${observedNamespace}, not the second fixture's ${inputs.secondNamespace}`,
    );
  }
  const observedName = await ui.fieldValue(/application name/i, 'the registration name field');
  if (observedName !== inputs.secondRegistration) {
    await ui.typeInto(
      /application name/i,
      inputs.secondRegistration,
      'the registration name field',
    );
  }
  // WI-1172 — the explicit declared-env choice (WI-1162 semantics, walked): the
  // 'Declared environments' fieldset renders whenever the manifest read answered —
  // INCLUDING the base-only case, where the product states the positive fact ("The
  // manifest declares no environments — a base-only deploy.") with ZERO radios. The
  // probe reads the fieldset's real facts (option count, the positive note, the explicit
  // Base card) and the pure decision proceeds on the note-as-stated, REQUIRES the
  // explicit Base pick when options stand, and refuses everything else (an empty
  // fieldset without the note, options without a Base card, options beside the note) —
  // the derived registration keeps the fixture's real expected name exactly, never a
  // suffix guessed from it.
  const pickerSeen = String(
    await ui.dom(
      `const d = [...document.querySelectorAll('[role="dialog"],[role="alertdialog"]')].filter((e) => e.offsetParent !== null).at(-1) ?? document;
       const fs = [...d.querySelectorAll('fieldset.choice-cards')].filter((f) => f.offsetParent !== null).find((f) => (f.querySelector('legend')?.innerText ?? '').trim() === 'Declared environments');
       if (!fs) return 'absent';
       const radios = [...fs.querySelectorAll('input[type="radio"]')];
       const note = (fs.textContent ?? '').includes('The manifest declares no environments');
       const base = radios.some((x) => [...(x.labels ?? [])].some((l) => (l.innerText ?? '').includes('Base (no environment)')));
       return 'r' + radios.length + ' n' + (note ? 1 : 0) + ' b' + (base ? 1 : 0);`,
    ),
  );
  const envFacts = (() => {
    if (pickerSeen === 'absent') {
      return { fieldsetPresent: false, radioCount: 0, saysBaseOnly: false, baseCardPresent: false };
    }
    const m = /^r(\d+) n([01]) b([01])$/.exec(pickerSeen);
    if (m === null) {
      return {
        fieldsetPresent: true,
        radioCount: -1,
        saysBaseOnly: false,
        baseCardPresent: false,
      }; // an unintelligible answer is the decision's refused arm, never a guess
    }
    return {
      fieldsetPresent: true,
      radioCount: Number(m[1]),
      saysBaseOnly: m[2] === '1',
      baseCardPresent: m[3] === '1',
    };
  })();
  const envDecision = declaredEnvDecision(envFacts);
  if (envDecision.action === 'refuse') {
    throw new Error(`the second registration's env choice is unmakeable: ${envDecision.why}`);
  }
  if (envDecision.action === 'pick-base') {
    await ui.checkChoice('Base (no environment)', 'radio');
  }
  // The wizard's own derivation fact: the step's hint names the exact Argo CD
  // registration the native prepare will derive — it must be exactly the fixture's
  // expected registration, said by the UI, not assumed by the walk.
  const proposed = await ui.state(
    'second-proposed-name',
    (t) => t.includes('Argo CD will register'),
    { scope: 'dialog', timeoutMs: 30_000 },
  );
  const proposedOk = proposedRegistrationMatches(proposed, inputs.secondRegistration);
  say(
    `the wizard derives exactly the fixture's expected registration ${inputs.secondRegistration}`,
    proposedOk,
    proposedOk ? 'the registration step\u2019s own hint' : String(proposed ?? '').slice(-300),
  );
  if (!proposedOk) {
    throw new Error(
      `the wizard's derived registration is not the fixture's ${inputs.secondRegistration}: ${String(proposed ?? '').slice(-300)}`,
    );
  }
  // The AppProject stands at the wizard's own default 'apps' — the walk never moves it:
  // a normal Remove (the stage below) needs an apps registration.
  const checkedProject = String(
    await ui.dom(
      `const d = [...document.querySelectorAll('[role="dialog"],[role="alertdialog"]')].filter((e) => e.offsetParent !== null).at(-1) ?? document;
       const fs = [...d.querySelectorAll('fieldset.choice-cards')].filter((f) => f.offsetParent !== null).find((f) => (f.querySelector('legend')?.innerText ?? '').trim() === 'AppProject');
       if (!fs) return 'missing-picker';
       const checked = fs.querySelector('input[type="radio"]:checked');
       if (!checked) return 'none-checked';
       return [...(checked.labels ?? [])].map((l) => (l.innerText ?? '').trim()).join(' ');`,
    ),
  );
  say(
    'the AppProject stands at apps (a normal Remove needs an apps registration)',
    checkedProject === 'apps',
    checkedProject,
  );
  if (checkedProject !== 'apps') {
    throw new Error(
      `the wizard's AppProject is ${checkedProject}, not apps — the walk leaves the second registration in apps`,
    );
  }
  results.stages['add-second'] = {
    observedNamespace,
    observedName,
    envChoice: {
      decision: envDecision.action,
      why: envDecision.why,
      fieldsetFacts: envFacts,
      probeAnswer: pickerSeen,
    },
    appProject: checkedProject,
  };
  await clickAct(app, ui, {
    re: /^Review$/,
    label: 'Review',
    effect: async () => {
      // The effect of "Review" is the confirm dialog's own submit button appearing.
      const raw = await ui.dom(
        `const d = [...document.querySelectorAll('[role="dialog"],[role="alertdialog"]')].filter((e) => e.offsetParent !== null).at(-1);
         const b = [...(d?.querySelectorAll('button[type="submit"]') ?? [])].filter((e) => e.offsetParent !== null);
         return b.length > 0 ? 'submit-present' : 'no';`,
      );
      return raw === 'submit-present' ? raw : false;
    },
    finalMs: 60_000,
    tag: 'the wizard\u2019s review',
  });
  const confirmed = await confirmPlan(app, ui, {
    confirmLabel: 'Register application',
    password: PASSWORD,
    timeoutMs: 60_000,
  });
  results.stages['add-second'].confirm = confirmed;
  results.stages['add-second'].preview = confirmed.previewText;
  // ── WI-1172: the accepted post-Add behavior (372c721b beside 0fa24a7a) ─────────────
  // The old wait — both registrations in list rows immediately after the confirm — is
  // REPLACED, not weakened. The created write's own sequence is: the toast (and, only
  // when the coverage notice fired, the persistent receipt modal) ride over the EXACT
  // readback — the flow closes itself and the host opens the created registration's OWN
  // detail page in the reviewed AppProject's scope. The walk:
  //   1. acknowledges ONLY a positively identified coverage receipt — its headline names
  //      the created registration and the honest gap is shown; an unclassified dialog
  //      fails the stage and is never clicked, dismissed or navigated past (no
  //      additional write: the spent plan cannot run again, and nothing retries);
  //   2. verifies the DETAIL page's own rendered readback — the identity and AppProject
  //      rows of the exact read's facts table — never the toast or a cached string;
  //   3. navigates back through the page's own back control;
  //   4. only then asserts BOTH registrations in DISTINCT list rows, independently.
  let landing;
  try {
    landing = await waitFor(
      async () => {
        const dlg = String((await ui.dialogText()) ?? '');
        const receipt = classifyCreatedReceipt(dlg, inputs.secondRegistration);
        const seen = await ui.probe();
        results.stages['add-second'] = {
          ...(results.stages['add-second'] ?? {}),
          landed: { receipt, standingDialog: dlg.slice(0, 400) },
          landedView: seen,
        };
        if (receipt === 'identified') return { kind: 'receipt', text: dlg };
        return detailReadbackVerdict(seen, {
          registration: inputs.secondRegistration,
          project: 'apps',
        }).ok
          ? { kind: 'detail' }
          : false;
      },
      READ_BOUND,
      'the created registration\u2019s own readback (or its positively identified coverage receipt)',
    );
  } catch (cause) {
    // The bound expired: name WHAT stood. An unclassified modal is the failure itself —
    // the walk never dismisses it blind to get on.
    const dlg = String((await ui.dialogText()) ?? '');
    if (classifyCreatedReceipt(dlg, inputs.secondRegistration) === 'foreign') {
      throw new Error(
        `an unclassified dialog stands after the created confirm — never clicked blind: ${dlg.slice(0, 300)}`,
      );
    }
    throw cause;
  }
  const pageOnLanding = String((await ui.pageText()) ?? '');
  results.stages['add-second'].toastObserved = {
    namedCreated: pageOnLanding.includes(`Registered ${inputs.secondRegistration}`),
    note: 'recorded only — never readback evidence',
  };
  if (landing.kind === 'receipt') {
    say(
      `the created registration's coverage receipt stands, positively identified for ${inputs.secondRegistration}`,
      true,
      'its own headline plus the no-credential gap',
    );
    await app.captureTo(path.join(evidence, 'add-second-receipt.png')).catch(() => {});
    // The one acknowledged way on: the receipt's own Done — the receipt's identification
    // above is what made THIS dialog clickable, and the effect is its own disappearance.
    await clickAct(app, ui, {
      re: /^Done$/,
      label: 'Done',
      effect: async () => {
        const dlg = String((await ui.dialogText()) ?? '');
        return classifyCreatedReceipt(dlg, inputs.secondRegistration) === 'identified'
          ? false
          : 'receipt-acknowledged';
      },
      finalMs: 45_000,
      tag: 'the coverage receipt\u2019s own Done',
    });
  }
  // The exact readback (372c721b): the detail page's own facts — the identity and
  // AppProject rows of the exact read — name the created registration. The toast and the
  // navigation argument are never evidence here; the rows are what the read ANSWERED.
  const detail = await waitFor(
    async () => {
      const seen = await ui.probe();
      results.stages['add-second'] = {
        ...(results.stages['add-second'] ?? {}),
        detailView: seen,
      };
      const verdict = detailReadbackVerdict(seen, {
        registration: inputs.secondRegistration,
        project: 'apps',
      });
      return verdict.ok ? verdict : false;
    },
    READ_BOUND,
    'the exact created registration\u2019s own detail readback (identity and AppProject from the rendered facts)',
  );
  say(
    `the exact readback names ${inputs.secondRegistration} in AppProject apps`,
    true,
    JSON.stringify({
      titled: detail.titled,
      identityRow: detail.identityRow,
      projectRow: detail.projectRow,
    }),
  );
  await app.captureTo(path.join(evidence, 'add-second-detail.png')).catch(() => {});
  // Back through the page's OWN control — the detail page's real back button, activated
  // like every other control — never a synthetic navigation.
  await clickAct(app, ui, {
    re: /^Back to applications$/,
    label: 'Back to applications',
    effect: async () => {
      const seen = await ui.probe();
      results.stages['add-second'] = {
        ...(results.stages['add-second'] ?? {}),
        backView: seen,
      };
      return (seen.buttons ?? []).some((b) => b.text === 'Add application') ? seen : false;
    },
    finalMs: READ_BOUND,
    tag: 'the detail page\u2019s own back',
  });
  // The INDEPENDENT list readback: BOTH registrations, each in exactly one DISTINCT row —
  // the old both-present assertion, made stricter. The rows come from the list's own
  // reached read, never from the add's toast or a cached string.
  const readback = await waitFor(
    async () => {
      const seen = await ui.probe();
      results.stages['add-second'] = {
        ...(results.stages['add-second'] ?? {}),
        listReadbackView: seen,
      };
      const reached = (seen.polling ?? []).some((line) => /^(Polling|Last read)/.test(line));
      const verdict = distinctRowsVerdict(seen.rows, {
        primary: inputs.registration,
        second: inputs.secondRegistration,
      });
      return reached && verdict.ok ? { seen, verdict } : false;
    },
    READ_BOUND,
    'the list\u2019s independent readback with BOTH registrations in DISTINCT rows',
  );
  say(
    'the list reads back the second AND the primary registration as two DISTINCT rows',
    true,
    JSON.stringify({
      primaryRow: readback.verdict.primaryRow,
      secondRow: readback.verdict.secondRow,
    }),
  );
  await app.captureTo(path.join(evidence, 'add-second.png')).catch(() => {});
  // No blanket panel-closing here (the old closePanel): the flow closed itself through
  // the exact readback, and the only modal that could stand — the identified coverage
  // receipt — was acknowledged through its own Done above. Nothing is dismissed blind
  // before the remove stage.
}

// WI-1143 — the removal-outcome capture: after the confirm settles (its submit button
// gone — the run has ENDED one way or the other), wait bounded for the shown result
// dialog — the applied/stopped receipts modal, a refused modal, or a failure modal —
// classify it with the shared pure vocabulary (d6-kind-remove-capture.mjs), record the
// variant, the dialog text and any receipt rows naming the registration, screenshot the
// modal, and only then let the stage proceed to Check applications. The unchanged cluster
// object alone cannot distinguish a stale-identity refusal, an uncertain write, a UI/focus
// loss, or a product bug — only the SHOWN outcome can, so it is captured BEFORE any
// navigation and never folded into a later observation. A `none` (no result dialog within
// the bound) is itself recorded as a FAILED assertion — that is the UI arm of the
// diagnosis, never a pass — while the stage continues: the readback and the pruning
// observations stay the one-shot fixture's most valuable remaining evidence, and the walk's
// exit still reports the failed assertion honestly. Nothing here re-executes, retries,
// re-reviews, or navigates.
async function captureRemovalOutcome({ app, ui, say, evidence, results, registration }) {
  const classify = async () => {
    const text = String((await ui.dialogText()) ?? '');
    return { text, variant: classifyRemovalOutcome(text) };
  };
  let seen = { text: '', variant: 'none' };
  try {
    seen = await waitFor(
      async () => {
        const got = await classify();
        return got.variant === 'none' ? false : got;
      },
      20_000,
      'the removal result dialog',
    );
  } catch {
    // The bound expired with no typed signature: record whatever dialog (if any) is up
    // now — an unclassified dialog is failure_other, no dialog at all is none.
    seen = await classify();
  }
  const seenProbe = await ui.probe().catch(() => ({}));
  const receipts = receiptRowsOf(seenProbe?.rows ?? [], registration);
  const outcome = {
    variant: seen.variant,
    dialogText: seen.text.slice(0, 4000),
    receipts,
  };
  results.stages['remove-second'] = {
    ...(results.stages['remove-second'] ?? {}),
    outcome,
  };
  await app.captureTo(path.join(evidence, 'remove-second-outcome.png')).catch(() => {});
  say(
    'removal outcome captured before check applications',
    seen.variant !== 'none',
    `${seen.variant}${
      receipts.length > 0 ? ` receipts=${JSON.stringify(receipts).slice(0, 500)}` : ''
    }`,
  );
  return outcome;
}

async function stageRemoveSecond({
  app,
  inputs,
  ui,
  say,
  evidence,
  results,
  observer,
  primaryArgo,
  primaryCrUid,
}) {
  // The second's ground truth BEFORE the remove: its Argo CR (exactly one), its workload
  // Deployment, and its per-workload apprafter CR — presence proven, never assumed.
  const argoList = await listArgoApplications(inputs, inputs.argoNamespace);
  if (!argoList.ok) throw new Error(`the Argo Application list is unreadable: ${argoList.error}`);
  const secondArgoCandidates = (argoList.value.items ?? []).filter((item) => {
    const meta = JSON.stringify({
      name: item.metadata?.name ?? null,
      labels: item.metadata?.labels ?? {},
      annotations: item.metadata?.annotations ?? {},
    });
    return (
      item.metadata?.name === inputs.secondRegistration ||
      meta.includes(`"${inputs.secondRegistration}"`)
    );
  });
  if (secondArgoCandidates.length !== 1) {
    throw new Error(
      `the second registration does not map to exactly one Argo Application CR (${secondArgoCandidates.length})`,
    );
  }
  const secondArgoName = secondArgoCandidates[0].metadata.name;
  results.stages['remove-second'] = {
    secondArgoName,
    secondArgoUid: secondArgoCandidates[0].metadata?.uid,
  };
  const secondDeployment = await observer.mustAppear('second-deployment-before-remove', () =>
    getNamedDeployment(inputs, inputs.secondNamespace, inputs.secondWorkload),
  );
  const secondCr = await observer.mustAppear('second-cr-before-remove', () =>
    getNamedApprafterApplication(inputs, inputs.secondNamespace, inputs.secondWorkload),
  );
  results.stages['remove-second'].deploymentBefore =
    secondDeployment !== null
      ? {
          uid: secondDeployment.metadata?.uid,
          image: secondDeployment.spec?.template?.spec?.containers?.[0]?.image ?? null,
        }
      : null;
  results.stages['remove-second'].crBefore =
    secondCr !== null ? String(secondCr.metadata?.uid) : null;
  // FRESH registration health + named baselines (live-proven ordering, reconciled WI-1145
  // from the WI-1137 pass): the second registration settles Synced/Healthy and its named
  // Deployment reaches a COMPLETE rollout BEFORE any remove ask, and the exact
  // UIDs/resourceVersions are recorded so the later pruning observations prove the removal
  // of THESE settled objects — never of maybe-not-yet-created ones.
  await waitFor(
    async () => {
      const named = await getNamedArgoApplication(inputs, inputs.argoNamespace, secondArgoName);
      if (!named.ok) return false;
      return named.value.status?.sync?.status === 'Synced' &&
        named.value.status?.health?.status === 'Healthy'
        ? named.value
        : false;
    },
    180_000,
    'the second registration to settle Synced+Healthy before the remove',
  );
  const secondDepReady = await waitFor(
    async () => {
      const named = await getNamedDeployment(inputs, inputs.secondNamespace, inputs.secondWorkload);
      if (!named.ok) return false;
      const facts = deploymentFacts(named.value);
      return facts.rolloutComplete && facts.uid ? facts : false;
    },
    180_000,
    'the second workload\u2019s Deployment ready before the remove',
  );
  const crNamed = await getNamedApprafterApplication(
    inputs,
    inputs.secondNamespace,
    inputs.secondWorkload,
  );
  const argoNamed = await getNamedArgoApplication(inputs, inputs.argoNamespace, secondArgoName);
  results.stages['remove-second'].baselines = {
    argo: argoNamed.ok
      ? {
          uid: argoNamed.value.metadata?.uid ?? null,
          resourceVersion: argoNamed.value.metadata?.resourceVersion ?? null,
          syncStatus: argoNamed.value.status?.sync?.status ?? null,
          healthStatus: argoNamed.value.status?.health?.status ?? null,
        }
      : null,
    cr: crNamed.ok
      ? {
          uid: crNamed.value.metadata?.uid ?? null,
          resourceVersion: crNamed.value.metadata?.resourceVersion ?? null,
        }
      : null,
    deployment: secondDepReady
      ? { uid: secondDepReady.uid ?? null, generation: secondDepReady.generation ?? null }
      : null,
  };

  // The UI: open the second registration, then the explicit choices and the guard.
  await clickAct(app, ui, {
    re: new RegExp(`^${inputs.secondRegistration.replaceAll('$', '\\$')}$`),
    label: inputs.secondRegistration,
    effect: () =>
      ui.state('remove-second-details', (t) => t.includes(inputs.secondWorkload), {
        scope: 'page',
        timeoutMs: 15_000,
      }),
    finalMs: READ_BOUND,
    tag: 'the second registration\u2019s row button',
  });
  await clickAct(app, ui, {
    re: /^Remove…$/,
    label: 'Remove…',
    effect: () =>
      ui.state('remove-second-dialog', (t) => t.includes(`Remove ${inputs.secondRegistration}`), {
        scope: 'dialog',
        timeoutMs: 15_000,
      }),
    finalMs: 45_000,
    tag: 'the remove section\u2019s dialog',
  });
  await ui.checkChoice(`Only this registration (${inputs.secondRegistration})`, 'radio');
  // The EXPLICIT data choice: cascading cleanup (synced resources removed), checked here.
  // Live-proven DOM (WI-1137 pass, reconciled WI-1145): the dialog exposes it as a RADIO
  // pair whose label text is itself truncated with an ellipsis ("Remove the synced
  // resou…"), so the match must use the unambiguous PREFIX and the radio kind — the pair
  // defaults to Remove, and checkChoice only activates when the state is not checked yet.
  await ui.checkChoice('Remove the synced res', 'radio');
  const removePrepareEffect = () =>
    ui.state(
      'remove-prepare',
      (t) => t.includes('Preparing the removal review') || t.includes('Remove application'),
      { scope: 'dialog', timeoutMs: 15_000 },
    );
  await clickAct(app, ui, {
    re: /^Review removal$/,
    label: 'Review removal',
    effect: removePrepareEffect,
    finalMs: 120_000,
    tag: 'the removal review',
  });
  const confirmed = await confirmPlan(app, ui, {
    confirmLabel: 'Remove application',
    guardText: inputs.secondRegistration,
    password: PASSWORD,
    timeoutMs: 120_000,
  });
  results.stages['remove-second'].confirm = confirmed;
  results.stages['remove-second'].preview = confirmed.previewText;
  // WI-1143: the SHOWN outcome (receipts / refusal / failure) is captured here — BEFORE
  // any navigation — so the fixture's results distinguish a stale/refused/uncertain end
  // from a product bug; see captureRemovalOutcome above.
  const removalOutcome = await captureRemovalOutcome({
    app,
    ui,
    say,
    evidence,
    results,
    registration: inputs.secondRegistration,
  });
  results.stages['remove-second'].outcomeVariant = removalOutcome.variant;
  // The typed guard's ACTUAL field value, read back by confirmPlan before the submit: the
  // named identity the mutation was authorized with is recorded, never assumed. A mismatch
  // is an honest FAIL (exit 1) — the stage continues so the readback and pruning stay the
  // one-shot fixture's remaining evidence.
  say(
    'the typed guard readiness is recorded',
    confirmed.guardValue === inputs.secondRegistration,
    `guard field value: ${JSON.stringify(confirmed.guardValue)}`,
  );
  const readbackEffect = async () => {
    const seen = await ui.probe();
    const text = JSON.stringify(seen.rows ?? []);
    results.stages['remove-second'] = {
      ...(results.stages['remove-second'] ?? {}),
      readbackView: seen,
    };
    return !text.includes(inputs.secondRegistration) && text.includes(inputs.registration)
      ? seen
      : false;
  };
  await clickAct(app, ui, {
    re: /^Check applications$/,
    label: 'Check applications',
    effect: readbackEffect,
    finalMs: REMOVE_READBACK_BOUND,
    tag: 'the removal outcome\u2019s check applications',
  });
  const readback = await waitFor(
    readbackEffect,
    REMOVE_READBACK_BOUND,
    'the list\u2019s readback: second gone, primary kept',
  );
  say(
    'the list reads the second registration back MISSING and keeps the primary',
    true,
    JSON.stringify((readback.rows ?? []).filter((r) => r.includes(inputs.registration))),
  );
  await app.captureTo(path.join(evidence, 'remove-second.png')).catch(() => {});
  // Close the removal outcome's status modal before the final observations — its inert
  // backdrop blocks every background control.
  await ui.closePanel();
  // PRUNING, observed on NAMED objects: the second's Argo CR and Deployment are gone;
  // the primary's Argo CR, its per-workload CR and every primary workload survive.
  const argoGone = await observer.mustBeGone(
    'second-argocd-deleted',
    () => getNamedArgoApplication(inputs, inputs.argoNamespace, secondArgoName),
    true,
  );
  const deploymentPruned = await observer.mustBeGone(
    'second-workload-pruned',
    () => getNamedDeployment(inputs, inputs.secondNamespace, inputs.secondWorkload),
    secondDeployment !== null,
  );
  const crGone = await observer.mustBeGone(
    'second-cr-removed',
    () => getNamedApprafterApplication(inputs, inputs.secondNamespace, inputs.secondWorkload),
    secondCr !== null,
  );
  const primarySurvives = await observer.observe(
    'primary-untouched-after-remove',
    EVENTUAL_BOUND,
    async () => {
      const argo = await getNamedArgoApplication(inputs, inputs.argoNamespace, primaryArgo.name);
      if (!argo.ok || argo.value.metadata?.uid !== primaryArgo.uid) return false;
      const cr = await getNamedApprafterApplication(inputs, inputs.appNamespace, inputs.workload);
      if (!cr.ok || cr.value.metadata?.uid !== primaryCrUid) return false;
      const survivors = {};
      for (const name of [inputs.workload, ...inputs.siblingWorkloadList]) {
        const dep = await getNamedDeployment(inputs, inputs.appNamespace, name);
        if (!dep.ok) return false;
        survivors[name] = dep.value.metadata?.uid ?? null;
      }
      return { argo: primaryArgo.uid, cr: primaryCrUid, deployments: survivors };
    },
  );
  results.stages['remove-second'] = {
    ...(results.stages['remove-second'] ?? {}),
    argoGone: argoGone !== null && argoGone !== false,
    deploymentPruned: deploymentPruned !== null && deploymentPruned !== false,
    crGone: crGone !== null && crGone !== false,
    primarySurvives: primarySurvives !== null,
  };
}

// ── main ────────────────────────────────────────────────────────────────────────────────

async function main() {
  const parsed = parseArgs(process.argv.slice(2));
  if (parsed === null || parsed.help === true) {
    if (parsed?.help === true) console.log(usage());
    process.exit(parsed?.help === true ? 0 : 2);
  }
  const inputs = {
    ...parsed,
    target: `kind-${parsed.clusterName}`,
    // The ONE validated kind context: the contract check refuses any name other than
    // `kind-<cluster>`, so an omitted --context defaults HERE — never a null argv entry.
    context: parsed.context ?? `kind-${parsed.clusterName}`,
  };
  const assertions = [];
  const say = makeSayer(assertions);
  const results = {
    scope:
      'WI-1139 D.6 native walk over a supervisor-provisioned disposable kind fixture (eleven visible-control actions; named-object evidence; no simulated output as kind evidence)',
    inputs: {
      application: inputs.application,
      fixtureRoot: inputs.fixtureRoot,
      clusterName: inputs.clusterName,
      kubeconfigPath: inputs.kubeconfig,
      context: inputs.context,
      target: inputs.target,
      registration: inputs.registration,
      logicalApp: inputs.logicalApp,
      workload: inputs.workload,
      siblingWorkloads: inputs.siblingWorkloadList,
      appNamespace: inputs.appNamespace,
      declarationImage: inputs.declarationImage,
      pinDigest: inputs.pinDigest,
      secondRegistration: inputs.secondRegistration,
      secondNamespace: inputs.secondNamespace,
      secondWorkload: inputs.secondWorkload,
      secondSource: inputs.secondSource,
      argoNamespace: inputs.argoNamespace,
      preflightOnly: inputs.preflightOnly,
    },
    fixtureChecks: [],
    fixtureEndpoint: null,
    attempts: [],
    stages: {},
    assertions,
    unverifiedStages: [],
    exits: {},
  };
  const runRootRef = { root: null };
  let exitCode = 1;
  let group = null;
  let session = null;
  let busDir = null;
  let seeded = null;
  try {
    const pre = await preflight(inputs, results);
    if (!pre.ok) {
      results.unmetFixture = pre.why;
      console.error(`UNMET FIXTURE (exit ${pre.exit ?? 4}): ${pre.why}`);
      exitCode = pre.exit ?? 4;
      return;
    }
    seeded = pre.seeded;
    runRootRef.root = seeded.root;
    say('the fixture contract held and the run state is seeded', true, seeded.root);
    if (inputs.preflightOnly) {
      exitCode = 0;
      results.attempts.push({ mode: 'preflight-only', result: 'passed' });
      return;
    }

    const launched = await stageLaunch({ inputs, results, seeded });
    group = launched.group;
    session = launched.session;
    busDir = launched.busDir;
    const app = session;
    const ui = await makeUi(app, { results });
    const evidence = seeded.evidence;
    const observer = makeObserver({ results, say });

    await stageUnlockAndOpenTarget({ app, inputs, results, ui, say, evidence });
    await stagePrimaryList({ app, inputs, ui, say, evidence, results });
    const primaryArgo = await discoverArgoRegistration({
      inputs,
      results,
      say,
      registration: inputs.registration,
    });
    await stageDetails({ app, inputs, ui, say, evidence, results });
    await stageLogs({ app, inputs, ui, say, evidence, results });
    await stageForward({ app, inputs, ui, say, evidence, results });
    await stageRestartSelected({ app, inputs, ui, say, evidence, results, observer });
    const pinContext = await stageRollbackPin({
      app,
      inputs,
      ui,
      say,
      evidence,
      results,
      observer,
      primaryArgo,
    });
    await stagePinSurvivesReconcile({
      inputs,
      results,
      say,
      observer,
      primaryArgo,
      pinContext,
    });
    await stageUnpin({ app, inputs, ui, say, evidence, results, observer, pinContext });
    const primaryCrUid = pinContext.crFacts?.uid ?? null;
    // The scaffold/validate doors live on the section's list page: back out of the drill-in.
    // Back out of the drill-in: the Applications nav being back IS the effect.
    await clickAct(app, ui, {
      re: /^Back to applications$/,
      label: 'Back to applications',
      effect: async () => {
        const seen = await ui.probe();
        const text = JSON.stringify(seen);
        return (seen.buttons ?? []).some((b) => b.text === 'Add application') &&
          text.includes(inputs.registration)
          ? seen
          : false;
      },
      finalMs: READ_BOUND,
      tag: 'the drill-in\u2019s own back',
    });
    const scaffold = await stageScaffold({ app, ui, say, evidence, results, seeded });
    await stageValidate({ app, ui, say, evidence, results }, scaffold);
    await stageAddSecond({ app, inputs, ui, say, evidence, results });
    await stageRemoveSecond({
      app,
      inputs,
      ui,
      say,
      evidence,
      results,
      observer,
      primaryArgo,
      primaryCrUid,
    });

    say(
      'one process end-to-end (the same pid the wrapper recorded)',
      app.pid === results.appPid && app.appAlive(),
      String(app.pid),
    );
    const ok = assertions.every((a) => a.ok);
    exitCode = ok ? 0 : 1;
    results.attempts.push({ mode: 'native-walk', result: ok ? 'passed' : 'assertions-failed' });
  } catch (cause) {
    console.error(cause.stack ?? String(cause));
    if (session !== null && seeded !== null) {
      try {
        await session.captureTo(path.join(seeded.evidence, 'failure.png'));
        console.log('failure screenshot saved');
      } catch {
        console.log('failure screenshot unavailable (session already gone)');
      }
    }
    exitCode = assertions.some((a) => !a.ok) ? 1 : exitCode === 4 ? 4 : exitCode === 3 ? 3 : 3;
    results.attempts.push({ mode: 'native-walk', error: String(cause.message ?? cause) });
  } finally {
    const exits = {};
    try {
      if (session !== null) {
        const { sessionDeleted } = await session.close();
        exits.appSessionDelete = sessionDeleted === true;
      }
    } catch (cause) {
      exits.appSessionDelete = `error: ${cause.message}`;
    }
    if (group !== null) {
      try {
        await stopGroup(group);
        exits.driverGroupStop = 'stopped';
      } catch (cause) {
        exits.driverGroupStop = `error: ${cause.message}`;
      }
    }
    if (session !== null) {
      try {
        await waitFor(
          async () => {
            try {
              process.kill(session.pid, 0);
              return false;
            } catch (gone) {
              if (gone.code === 'ESRCH') return true;
              throw gone;
            }
          },
          20_000,
          `app pid ${session.pid} gone after cleanup`,
        );
        exits.appPidGone = true;
      } catch {
        exits.appPidGone = false;
      }
    }
    // The run state carries the embedded kubeconfig: it is REMOVED, always.
    try {
      if (runRootRef.root !== null) fs.rmSync(runRootRef.root, { recursive: true, force: true });
      exits.runStateGone = runRootRef.root === null || !fs.existsSync(runRootRef.root);
    } catch {
      exits.runStateGone = false;
    }
    try {
      if (busDir !== null) fs.rmSync(busDir, { recursive: true, force: true });
      exits.busDirGone = busDir === null || !fs.existsSync(busDir);
    } catch {
      exits.busDirGone = false;
    }
    if (
      exitCode === 0 &&
      !(
        exits.appSessionDelete === true &&
        exits.driverGroupStop === 'stopped' &&
        exits.appPidGone === true &&
        exits.runStateGone === true &&
        exits.busDirGone === true
      )
    ) {
      exitCode = 3;
      const last = results.attempts.at(-1);
      if (last !== undefined) last.result = 'cleanup-failed';
    }
    results.exits = exits;
    results.exit = exitCode;
    writeResults(results, seeded);
    const passed = assertions.filter((a) => a.ok).length;
    console.log(
      `walk ${exitCode === 0 ? 'PASSED' : 'FAILED'}: ${passed}/${assertions.length}, unverified: ${results.unverifiedStages.length > 0 ? results.unverifiedStages.join(', ') : 'none'}, exit ${exitCode}`,
    );
    console.log(`exits: ${JSON.stringify(exits)}`);
    // The ONE exit point: the refusal paths above `return` out of the try, so the exit
    // must happen here — after the finally's cleanup, results and logs.
    process.exit(exitCode);
  }
}

/** Stage output always lands — including a refused fixture and a failed tool. The
    fallback file lives in the owned .artifacts base; no kubeconfig content is ever in
    results, on success or failure. */
function writeResults(results, seeded) {
  let resultsPath = null;
  try {
    if (seeded !== null) {
      resultsPath = path.join(seeded.evidence, 'results.json');
    } else {
      fs.mkdirSync(path.join(import.meta.dirname, '.artifacts'), { recursive: true });
      fs.chmodSync(path.join(import.meta.dirname, '.artifacts'), 0o700);
      resultsPath = path.join(
        import.meta.dirname,
        '.artifacts',
        `wi1139-results-${Date.now()}.json`,
      );
    }
    fs.writeFileSync(resultsPath, `${JSON.stringify(results, null, 2)}\n`);
    console.log(`results: ${resultsPath}`);
    if (seeded !== null) console.log(`evidence: ${seeded.evidence}`);
  } catch (cause) {
    console.error(`results.json write failed: ${cause.message}`);
  }
}

await main();
