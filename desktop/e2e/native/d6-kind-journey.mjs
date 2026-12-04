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
//     logs      the selected workload's pod row ask ("Logs <pod>") → "Read logs" → real
//               lines → "Stop" → the owned run closed.
//     open      "Forward only" → a ready loopback address → REAL HTTP against it while
//               the forward is open → "Stop" → the address refuses again once closed.
//     restart   ONLY the selected workload: its restartedAt changes AND completes a ready
//               rollout while every sibling's restartedAt stays byte-identical.
//     rollback  the supplied --pin-digest (guaranteed different from the declaration) is
//               pinned through the dialog; the named per-workload apprafter Application
//               CR (uid recorded) then carries the pin annotation as a COMPLETE
//               subject@sha256 placed by an SSA Apply managed-fields entry (manager and
//               subresource recorded), and the named Deployment's image is the same
//               complete subject@digest.
//     survive   the pin survives a GENUINE subsequent Argo reconcile (the registration's
//               Argo Application CR advances reconciledAt/resourceVersion past the pin)
//               while the declaration still says the different image — no reconcile, no
//               credit: the stage goes unverified instead.
//     unpin     the named CR's pin annotation is cleared (it demonstrably existed), and
//               the SAME Deployment uid rolls BACK to the declaration image and completes
//               a ready rollout.
//     scaffold  the standalone Scaffold panel generates a manifest into an owned empty
//               folder; the folder's own files are verified on disk.
//     validate  the standalone Validate panel answers about that same folder.
//     add (2nd) the wizard registers a SECOND, independent registration (--second-*)
//               from its own checkout fixture; the list then carries BOTH rows.
//     remove    ONLY the second registration, with the explicit cascading-data choice:
//               its Argo Application CR and its workload Deployment are observed gone
//               (both demonstrably existed first) while the primary's registration, its
//               named Application CRs and every primary workload survive untouched.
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
import { parseArgs, preflight, usage } from './d6-kind-contract.mjs';
import {
  deploymentFacts,
  getNamedApprafterApplication,
  getNamedArgoApplication,
  getNamedDeployment,
  listArgoApplications,
  pinFacts,
} from './d6-kind-kubectl.mjs';
import { confirmPlan, makeSayer, makeUi } from './d6-kind-ui.mjs';
import { onPath } from './native-session.mjs';

const PASSWORD = 'apprafter-native-journey-password'; // fixed synthetic fixture password
const LOCK_TITLE_TEXT = 'AppRafter is locked';
const TARGETS_TITLE_TEXT = 'Open a cluster';
const ADDRESS_BOUND = 15_000;
const COLD_START_BOUND = 90_000; // the first WebKitGTK paint under a fresh Xvfb
const READ_BOUND = 120_000; // one live read of a REAL cluster (discovery included)
const EVENTUAL_BOUND = 120_000; // one controller's bounded eventual-state observation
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
  await ui.activate(openTab, `Open ${inputs.target}`);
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
      results.stages['primary-list'] = { view };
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
    { timeoutMs: 30_000 },
  );
  const view = await waitFor(
    async () => {
      const seen = await ui.probe();
      results.stages.details = { view };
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
  const workloadButtons = (view.buttons ?? []).filter((b) =>
    [inputs.workload, ...inputs.siblingWorkloadList].includes(b.text),
  );
  say(
    'the drill-in carries its own pick buttons for the selected and sibling workloads',
    workloadButtons.length === 1 + inputs.siblingWorkloadList.length,
    JSON.stringify(workloadButtons.map((b) => b.text)),
  );
  // The selected workload is picked by its own name button — the page's one pick path.
  const pick = workloadButtons.find((b) => b.text === inputs.workload);
  if (pick === undefined) throw new Error('the selected workload\u2019s pick button is missing');
  await ui.activate(
    await app.findUsing('xpath', `//button[normalize-space()='${inputs.workload}']`, 20_000),
    `pick ${inputs.workload}`,
  );
  await waitFor(
    async () => {
      const seen = await ui.probe();
      results.stages.details = { ...(results.stages.details ?? {}), pickedView: seen };
      const picked = (seen.buttons ?? []).find((b) => b.text === inputs.workload);
      return picked?.disabled === true;
    },
    30_000,
    'the selected workload\u2019s picked state',
  );
  say(
    `the selected workload ${inputs.workload} is the page\u2019s pick`,
    true,
    'pick button disabled = chosen',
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
  );
  await ui.clickButton(/^Read logs$/, 'the finite log read');
  const lines = await waitFor(
    async () => {
      const out = await ui.dom(
        `const list = document.querySelector('ul[aria-label="Log output"]');
         if (list === null) return JSON.stringify({ present: false, count: 0 });
         return JSON.stringify({ present: true, count: list.children.length, head: (list.textContent ?? '').slice(0, 400) });`,
      );
      const parsed = out === null ? null : JSON.parse(out);
      results.stages.logs = { ...(results.stages.logs ?? {}), output: parsed };
      return parsed !== null && parsed.present === true && parsed.count > 0 ? parsed : false;
    },
    READ_BOUND,
    'the selected pod\u2019s log lines',
  );
  say(
    'the owned log run served the selected pod\u2019s lines',
    true,
    `${lines.count} lines — ${String(lines.head).slice(0, 120)}`,
  );
  await app.captureTo(path.join(evidence, 'logs.png')).catch(() => {});
  await ui.clickButton(/^Stop$/, 'the log run\u2019s own stop');
  const stopped = await waitFor(
    async () => {
      const seen = await ui.probe();
      return !(seen.buttons ?? []).some((b) => b.text === 'Stop');
    },
    FORWARD_CLOSE_BOUND,
    'the log run\u2019s Stop to end it',
  );
  say('the log run is owned-closed (Stop gone)', stopped, 'stop gone');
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

async function stageForward({ app, ui, say, evidence, results }) {
  await ui.clickButton(/^Forward only$/, 'the no-browser forward ask');
  const ready = await waitFor(
    async () => {
      const out = await ui.dom(
        `const el = document.querySelector('[aria-label="Ready forward"]');
         if (el === null) return null;
         const text = (el.textContent ?? '').replace(/\\s+/g, ' ').trim();
         const m = text.match(/https?:\\/\\/[^\\s]+/);
         return JSON.stringify({ text: text.slice(0, 200), address: m === null ? null : m[0] });`,
      );
      const parsed = out === null || out === '' ? null : JSON.parse(out);
      results.stages['forward-open'] = { ...(results.stages['forward-open'] ?? {}), ready: parsed };
      return parsed !== null &&
        /^https?:\/\/(127\.0\.0\.1|localhost|\[::1\])[:/]/.test(parsed.address ?? '')
        ? parsed
        : false;
    },
    EVENTUAL_BOUND,
    'the forward\u2019s ready loopback address',
  );
  say('the forward served a loopback ready address', true, ready.address);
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
  await ui.clickButton(/^Stop$/, 'the forward\u2019s own stop');
  const closed = await waitFor(
    async () => {
      const seen = await ui.probe();
      const stopGone = !(seen.buttons ?? []).some((b) => b.text === 'Stop');
      const said = (seen.stateTexts ?? []).some((t) => t.includes('no longer served'));
      results.stages['forward-closed'] = { stopGone, said };
      return stopGone && said;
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
    'the closed address to refuse connections again',
  );
  say(
    'the forward is owned-closed and the address refuses again',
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
  await ui.clickButton(/^Restart this workload…$/, 'the selected workload\u2019s restart ask');
  await ui.state(
    'restart-review',
    (t) => t.includes('Preparing the restart review') || t.includes('Restart workloads'),
    { scope: 'dialog', timeoutMs: 60_000 },
  );
  const confirmed = await confirmPlan(app, ui, {
    confirmLabel: 'Restart workloads',
    password: PASSWORD,
  });
  results.stages.restart = { ...(results.stages.restart ?? {}), confirm: confirmed };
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
  // ACCEPTANCE: the SELECTED deployment's pod-template stamp changed; the siblings' did not.
  const accepted = await observer.observe('restart-selected-accepted', EVENTUAL_BOUND, async () => {
    const after = await getNamedDeployment(inputs, inputs.appNamespace, inputs.workload);
    if (!after.ok) return false;
    const facts = deploymentFacts(after.value);
    const before = baseline[inputs.workload];
    return facts.restartedAt !== null &&
      before !== undefined &&
      facts.restartedAt !== before.restartedAt &&
      facts.uid === before.uid
      ? { restartedAt: facts.restartedAt, uid: facts.uid }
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
  if (depFacts !== null && depFacts.image !== inputs.declarationImage) {
    throw new Error(
      `the selected workload no longer serves the declaration image: ${depFacts.image} vs ${inputs.declarationImage}`,
    );
  }
  results.stages.pin = { crBefore: crFacts, deploymentBefore: depFacts, argo: primaryArgo };
  await ui.clickButton(/^Roll back…$/, 'the rollback section\u2019s dialog');
  await ui.state('rollback-dialog', (t) => t.includes('Roll back'), {
    scope: 'dialog',
    timeoutMs: 30_000,
  });
  await ui.checkChoice('A specific revision or image digest', 'radio');
  await ui.typeInto(/Revision or digest/i, inputs.pinDigest, 'the digest field');
  await ui.clickButton(/^Review rollback$/, 'the rollback review');
  await ui.state(
    'rollback-prepare',
    (t) => t.includes('Preparing the rollback review') || t.includes('Roll back'),
    { scope: 'dialog', timeoutMs: 60_000 },
  );
  const confirmed = await confirmPlan(app, ui, { confirmLabel: 'Roll back', password: PASSWORD });
  results.stages.pin = { ...(results.stages.pin ?? {}), confirm: confirmed };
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
  // The NAMED apprafter Application CR: the pin annotation as a COMPLETE subject@digest,
  // placed by an SSA Apply entry (manager/subresource recorded — never credential bytes).
  const pinPlaced = await observer.observe('pin-applied-on-named-cr', EVENTUAL_BOUND, async () => {
    const after = await getNamedApprafterApplication(inputs, inputs.appNamespace, inputs.workload);
    if (!after.ok) return false;
    const facts = pinFacts(after.value);
    return facts.pin !== null &&
      facts.completeSubjectDigest &&
      facts.pin.endsWith(`@${inputs.pinDigest}`) &&
      facts.applyManager !== null &&
      typeof facts.applySubresource === 'string'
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
        facts.image.endsWith(`@${inputs.pinDigest}`) &&
        facts.uid === depFacts?.uid
        ? { image: facts.image, uid: facts.uid }
        : false;
    },
  );
  results.stages.pin = {
    ...(results.stages.pin ?? {}),
    pinPlaced: pinPlaced !== null ? pinPlaced : null,
    imageApplied: imageApplied !== null,
  };
  return { crFacts, depFacts, pinFactsObserved: pinPlaced };
}

/** The pin must survive a GENUINE subsequent reconcile of the registration's Argo
    Application CR while its declaration still names the DIFFERENT image. No reconcile in
    the bound means the stage is UNVERIFIED — never a pass. */
async function stagePinSurvivesReconcile({ inputs, results, say, observer, primaryArgo, pinned }) {
  if (pinned === null) {
    results.unverifiedStages.push('pin-survives-reconcile');
    say(
      'pin-survives-reconcile (mandatory observation)',
      false,
      'skipped: the pin itself was never proven',
    );
    return false;
  }
  const survived = await observer.observe('pin-survives-reconcile', RECONCILE_BOUND, async () => {
    const argo = await getNamedArgoApplication(inputs, inputs.argoNamespace, primaryArgo.name);
    if (!argo.ok) return false;
    const reconciledAt = argo.value.status?.reconciledAt ?? null;
    const resourceVersion = argo.value.metadata?.resourceVersion ?? null;
    const advanced =
      (reconciledAt !== null && reconciledAt !== primaryArgo.reconciledAt) ||
      (resourceVersion !== null && resourceVersion !== primaryArgo.resourceVersion);
    if (!advanced) return false; // the genuine reconcile has not happened yet — keep waiting
    const cr = await getNamedApprafterApplication(inputs, inputs.appNamespace, inputs.workload);
    if (!cr.ok) return false;
    const facts = pinFacts(cr.value);
    const dep = await getNamedDeployment(inputs, inputs.appNamespace, inputs.workload);
    if (!dep.ok) return false;
    const depFacts = deploymentFacts(dep.value);
    const pinIntact =
      typeof facts.pin === 'string' &&
      facts.pin.endsWith(`@${inputs.pinDigest}`) &&
      facts.pinnedAt !== null;
    const imagePinned =
      typeof depFacts.image === 'string' && depFacts.image.endsWith(`@${inputs.pinDigest}`);
    return pinIntact && imagePinned
      ? {
          reconciledAt,
          resourceVersion,
          pin: facts.pin,
          applyManager: facts.applyManager,
          image: depFacts.image,
          declarationRemains: inputs.declarationImage,
        }
      : { advanced: true, pinIntact, imagePinned, failed: true };
  });
  if (survived !== null && survived?.failed === true) {
    // The reconcile DID run and the pin did NOT survive: a real finding, named as failed.
    results.unverifiedStages.push('pin-survived-verdict');
    say(
      'pin-survived-verdict (mandatory observation)',
      false,
      `the reconcile ran and the pin did not hold: ${JSON.stringify(survived)}`,
    );
  }
  return survived !== null && survived?.failed !== true;
}

async function stageUnpin({ app, inputs, ui, say, evidence, results, observer, pinContext }) {
  const { depFacts, pinFactsObserved } = pinContext;
  await ui.clickButton(/^Review the pin…$/, 'the pin review ask');
  await ui.state(
    'unpin-prepare',
    (t) => t.includes('Preparing the unpin review') || t.includes('Release the pin'),
    { scope: 'dialog', timeoutMs: 60_000 },
  );
  const confirmed = await confirmPlan(app, ui, {
    confirmLabel: 'Release the pin',
    password: PASSWORD,
  });
  results.stages.unpin = { confirm: confirmed };
  await ui.state(
    'unpin-receipt',
    (t) => t.includes('Unpin receipt') || t.includes('Check status'),
    { scope: 'dialog', timeoutMs: 60_000 },
  );
  say('the unpin receipt is shown', true, 'Unpin receipt');
  await app.captureTo(path.join(evidence, 'unpin-receipt.png')).catch(() => {});
  await ui.clickButton(/^Check status$/, 'the unpin receipt\u2019s check status');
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
  // ROLLBACK: the SAME Deployment uid serves the declaration image again, ready.
  const rolledBack = await observer.observe(
    'unpin-rolled-back-to-declaration',
    EVENTUAL_BOUND,
    async () => {
      const after = await getNamedDeployment(inputs, inputs.appNamespace, inputs.workload);
      if (!after.ok) return false;
      const facts = deploymentFacts(after.value);
      return facts.image === inputs.declarationImage &&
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
}

// ── scaffold / validate — the local doors ───────────────────────────────────────────────

async function stageScaffold({ app, ui, say, evidence, results, seeded }) {
  const folder = path.join(seeded.root, `scaffold-${Date.now()}`);
  fs.mkdirSync(folder, { recursive: true });
  fs.chmodSync(folder, 0o700);
  results.stages.scaffold = { folder };
  await ui.clickButton(/^Scaffold project(?:…|\.\.\.)?$/i, 'the standalone Scaffold door');
  await ui.state('scaffold-dialog', (t) => t.includes('Scaffold'), {
    scope: 'dialog',
    timeoutMs: 30_000,
  });
  await ui.typeInto(/folder|directory|project/i, folder, 'the scaffold folder field');
  await ui.clickButton(
    /^(?:Detect runtimes?|Inspect(?: folder| project)?|Read (?:folder|project))$/i,
    'the runtime detection',
  );
  await ui.state('scaffold-detection', (t) => /\bruntime\b/i.test(t) && /\bnamespace\b/i.test(t), {
    scope: 'dialog',
    timeoutMs: READ_BOUND,
  });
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
  await ui.clickButton(
    /^(?:Review(?: the)?(?: manifest| scaffold| changes)?|Review (?:creation|replacement))(?:…|\.\.\.)?$/i,
    'the scaffold review',
  );
  const confirmed = await confirmPlan(app, ui, {
    confirmLabel: 'Generate manifest',
    password: PASSWORD,
    timeoutMs: 60_000,
  });
  results.stages.scaffold.confirm = confirmed;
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
  await ui.clickButton(/^Validate manifest(?:…|\.\.\.)?$/i, 'the standalone Validate door');
  await ui.state('validate-dialog', (t) => t.includes('Validate manifest'), {
    scope: 'dialog',
    timeoutMs: 30_000,
  });
  await ui.typeInto(/folder|directory|\.cue|package/i, folder, 'the validate folder field');
  await ui.clickButton(/^Validate$/, 'the validate ask');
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
  // The scope line must name the EXPECTED generated file, and the dialog must be about
  // THIS folder — not any project's verdict. Anchored to the line's end: the file name's
  // own dot (Application.cue) must not truncate the capture.
  const scopeLine = /^Evaluated \d+ files? — .*: (.*)\.$/m.exec(outcome)?.[0] ?? null;
  const namesExpectedFile = typeof scopeLine === 'string' && scopeLine.includes('Application.cue');
  const namesThisFolder = outcome.includes(folder);
  // The freshly scaffolded project declares exactly its own application: the roster must
  // carry its recorded name (the honest zero would mean the scaffold declared nothing).
  const rosterHasApplication = outcome.includes(appName);
  const rosterNamespace =
    appName === '' || appNamespace === '' ? null : outcome.includes(appNamespace);
  results.stages.validate = {
    headline,
    scopeLine,
    rosterHasApplication,
    namesThisFolder,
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
    'the verdict is bound to THIS folder, not another project\u2019s answer',
    namesThisFolder,
    folder,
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
  await ui.clickButton(/^Add application$/, 'the add wizard\u2019s own door');
  await ui.state('second-wizard', (t) => t.includes(`Add application to ${inputs.target}`), {
    scope: 'dialog',
    timeoutMs: 30_000,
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
  await ui.clickButton(/^Continue$/, 'the source step\u2019s continue');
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
  results.stages['add-second'] = { observedNamespace, observedName };
  await ui.clickButton(/^Review$/, 'the wizard\u2019s review');
  const confirmed = await confirmPlan(app, ui, {
    confirmLabel: 'Register application',
    password: PASSWORD,
    timeoutMs: 60_000,
  });
  results.stages['add-second'].confirm = confirmed;
  const view = await waitFor(
    async () => {
      const seen = await ui.probe();
      results.stages['add-second'] = {
        ...(results.stages['add-second'] ?? {}),
        readbackView: seen,
      };
      const text = JSON.stringify(seen.rows ?? []);
      return text.includes(inputs.secondRegistration) && text.includes(inputs.registration)
        ? seen
        : false;
    },
    READ_BOUND,
    'the list\u2019s readback with BOTH registrations',
  );
  say(
    'the list reads back the second AND the primary registration',
    true,
    JSON.stringify(
      (view.rows ?? []).filter(
        (r) => r.includes(inputs.secondRegistration) || r.includes(inputs.registration),
      ),
    ),
  );
  await app.captureTo(path.join(evidence, 'add-second.png')).catch(() => {});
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

  // The UI: open the second registration, then the explicit choices and the guard.
  await ui.clickButton(
    new RegExp(`^${inputs.secondRegistration.replaceAll('$', '\\$')}$`),
    'the second registration\u2019s row button',
    { timeoutMs: 30_000 },
  );
  await ui.state('remove-second-details', (t) => t.includes(inputs.secondWorkload), {
    scope: 'page',
    timeoutMs: READ_BOUND,
  });
  await ui.clickButton(/^Remove…$/, 'the remove section\u2019s dialog');
  await ui.state('remove-second-dialog', (t) => t.includes(`Remove ${inputs.secondRegistration}`), {
    scope: 'dialog',
    timeoutMs: 30_000,
  });
  await ui.checkChoice(`Only this registration (${inputs.secondRegistration})`, 'radio');
  // The EXPLICIT data choice: cascading cleanup (synced resources removed), checked here.
  await ui.checkChoice('Remove the synced resources too', 'checkbox');
  await ui.clickButton(/^Review removal$/, 'the removal review');
  await ui.state(
    'remove-prepare',
    (t) => t.includes('Preparing the removal review') || t.includes('Remove application'),
    { scope: 'dialog', timeoutMs: 120_000 },
  );
  const confirmed = await confirmPlan(app, ui, {
    confirmLabel: 'Remove application',
    guardText: inputs.secondRegistration,
    password: PASSWORD,
    timeoutMs: 120_000,
  });
  results.stages['remove-second'].confirm = confirmed;
  await ui.clickButton(/^Check applications$/, 'the removal outcome\u2019s check applications');
  const readback = await waitFor(
    async () => {
      const seen = await ui.probe();
      const text = JSON.stringify(seen.rows ?? []);
      results.stages['remove-second'] = {
        ...(results.stages['remove-second'] ?? {}),
        readbackView: seen,
      };
      return !text.includes(inputs.secondRegistration) && text.includes(inputs.registration)
        ? seen
        : false;
    },
    READ_BOUND,
    'the list\u2019s readback: second gone, primary kept',
  );
  say(
    'the list reads the second registration back MISSING and keeps the primary',
    true,
    JSON.stringify((readback.rows ?? []).filter((r) => r.includes(inputs.registration))),
  );
  await app.captureTo(path.join(evidence, 'remove-second.png')).catch(() => {});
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
    await stageForward({ app, ui, say, evidence, results });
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
      pinned: pinContext.pinFactsObserved,
    });
    await stageUnpin({ app, inputs, ui, say, evidence, results, observer, pinContext });
    const primaryCrUid = pinContext.crFacts?.uid ?? null;
    // The scaffold/validate doors live on the section's list page: back out of the drill-in.
    await ui.clickButton(/^Back to applications$/, 'the drill-in\u2019s own back');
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
