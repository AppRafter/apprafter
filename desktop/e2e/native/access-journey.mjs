// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// WI-999 — the complete ACCESS journey on the isolated Linux desktop fixture,
// in ONE real test-build WebView session (the accepted WI-989 harness, the
// same owned shapes, no new machinery):
//
//   owned Xvfb + owned private D-Bus  (approval-bus/session.mjs's group: the
//     accepted xvfb-run -a → dbus-daemon → tauri-driver shape with the
//     address-capture step; the app's whole process tree inherits THAT bus
//     and THAT display)
//   owned loopback cluster            (fixture.mjs: the WI-840 fake Kubernetes
//     API with WI-999's PlatformStack access phases; REAL pinned kubectl
//     reads through the app's own read path only)
//   no bus helpers                    (this walk asserts the OVERVIEW's DOM
//     and the fixture's ledgers; it needs no notification recorder and no
//     tray watcher — the approvals walk stays WI-989's)
//
// The walk (every flip is the fixture's IN-MEMORY phase switch — no HTTP
// control route, no app restart, no injected IPC, no invented native event;
// transitions ride the tab's own live cadence, the saved 5 s poll):
//
//   unlock → Targets → the ordinary "Open native-fixture" button → Overview
//   A  baseline      platform "ok" + applications "healthy": the Platform
//                    card shows the baseline marker version 0.2.81 fresh, the
//                    Backups card says Not enabled (the stack was read), the
//                    Applications card is healthy, no access panel.
//   B  platform 403  platform "forbidden" + applications "held": the Platform
//                    card localizes the refusal ("was not read … Forbidden"),
//                    the reach stays Reached (B70 — no access panel, no false
//                    offline), and the SURVIVING sections show FRESH data —
//                    the Applications card now carries the held marker
//                    ("Fixture dependency is not ready") that the baseline
//                    never showed, proving a real re-read, not stale cards.
//   C  platform 401  platform "unauthorized": the page's cards are replaced
//                    by the refused-credentials panel —
//                    "<target> refused this computer’s credentials", the
//                    cached-kubeconfig guidance, kubectl's Unauthorized words
//                    in the meta — and never an offline classification
//                    ("Can’t reach", "did not answer" stay absent).
//   D  restored      platform "ok-restored" + applications "healthy": the
//                    SAME process and tab show fresh data again, bound to the
//                    DISTINCT restored marker version 0.2.82 (a value no
//                    earlier stage ever served) and the healthy rollup, with
//                    the access panel gone.
//
// Every stage's displayed facts are bound to the fixture's read ledgers: the
// walk first waits until the PlatformStack GET ledger's LAST entry names the
// stage's phase (and the ApplicationList ledger its application phase), then
// settles one window, then asserts the DOM. Evidence is bounded: per-stage
// screenshots, per-stage ledger tails, a routes summary (method, path,
// status — never headers/auth), results.json. Synthetic data only; no host
// display, no host session bus, no ambient credentials, no network beyond
// the owned loopback listener.
//
// Usage (from desktop/, in the nix devshell):
//   bun e2e/native/access-journey.mjs --application <abs built binary>
// Exits 0 passed · 1 assertion/scenario failure · 2 usage · 3 startup/cleanup failure.

import fs from 'node:fs';
import path from 'node:path';
import {
  awaitDriverReady,
  fixtureEnv,
  LOCK_FIELD,
  LOCK_SCREEN,
  ownedAddressOf,
  startAppSession,
  startBusDriverGroup,
  stopGroup,
  waitFor,
  writeBusConf,
} from './approval-bus/session.mjs';
import { createFixture } from './fixture.mjs';
import { onPath } from './native-session.mjs';

const HERE = import.meta.dirname;
const BASE = path.join(HERE, '.artifacts'); // the only owned fixture base
const PASSWORD = 'apprafter-native-journey-password'; // fixed synthetic fixture password
const TARGET = 'native-fixture';
const W3C_ELEMENT = 'element-6066-11e4-a52e-4f735466cecf';
const LOCK_TITLE_TEXT = 'AppRafter is locked';
const TARGETS_TITLE_TEXT = 'Open a cluster';
const ADDRESS_BOUND = 15_000;
const COLD_START_BOUND = 90_000; // the first WebKitGTK paint under a fresh Xvfb
const BASELINE_BOUND = 150_000; // the first live cycle: the tab's own status read
const TRANSITION_BOUND = 120_000; // the next 5 s poll + one full status read
const SETTLE_MS = 5_000; // let a stage's own commit finish before the verdict
const VERSION_BASELINE = '0.2.81';
const VERSION_RESTORED = '0.2.82';
const HELD_MESSAGE = 'Fixture dependency is not ready';
const REFUSED_TITLE = `${TARGET} refused this computer\u2019s credentials`;
const REFUSED_GUIDANCE = 'The cached kubeconfig may be out of date.';
// Words that must NEVER describe the 403/401 stages: a false offline
// classification is the exact defect this walk exists to catch.
const OFFLINE_WORDS = ['Can\u2019t reach', 'did not answer', 'network'];
const REFUSED_WORD = 'refused this computer';

/** The visible DOM of the one WebView, as one bounded JSON view. */
const PROBE_SCRIPT = `const visible = (el) => !!(el && el.offsetParent !== null);
const texts = (sel) => [...document.querySelectorAll(sel)].filter(visible).map((e) => (e.textContent ?? '').trim());
const cards = {};
for (const node of [...document.querySelectorAll('section.card')].filter(visible)) {
  const title = node.querySelector('.card-title')?.textContent?.trim();
  if (typeof title === 'string' && cards[title] === undefined) {
    cards[title] = (node.querySelector('.card-body')?.textContent ?? '').replace(/\\s+/g, ' ').trim();
  }
}
return JSON.stringify({
  title: texts('h1.page-title'),
  tabs: [...document.querySelectorAll('button[role="tab"][aria-selected="true"]')]
    .filter(visible)
    .map((b) => b.getAttribute('aria-label')),
  stateTitles: texts('.state-title'),
  stateTexts: texts('.state-text'),
  stateMetas: texts('.state-meta'),
  stateActions: texts('.state-actions button'),
  polling: texts('.read-tab-preview-polling'),
  cards,
});`;

function parseArgs(argv) {
  let application = null;
  for (let i = 0; i < argv.length; i += 1) {
    if (argv[i] === '--application') [application, i] = [argv[i + 1] ?? null, i + 1];
    else if (argv[i]?.startsWith('--application=')) application = argv[i].slice(15);
    else return console.error(`unknown argument: ${argv[i]}`) || null;
  }
  if (!application || !path.isAbsolute(application)) {
    console.error(
      'usage: bun e2e/native/access-journey.mjs --application <absolute built binary> (--application missing or relative)',
    );
    return null;
  }
  try {
    if (!fs.statSync(application).isFile()) throw new Error('not a regular file');
    fs.accessSync(application, fs.constants.X_OK);
  } catch (cause) {
    console.error(`--application is not an executable file: ${application} (${cause.message})`);
    return null;
  }
  return { application };
}

async function main() {
  const args = parseArgs(process.argv.slice(2));
  if (args === null) process.exit(2);
  const missing = ['kubectl'].filter((name) => !onPath(name));
  if (missing.length > 0)
    process.exit(console.error(`missing devshell tooling on PATH: ${missing.join(', ')}`) || 3);

  fs.mkdirSync(BASE, { recursive: true });
  fs.chmodSync(BASE, 0o700);
  const evidence = fs.mkdtempSync(path.join(BASE, 'access-'));
  fs.chmodSync(evidence, 0o700);
  // The bus socket's home sits on a SHORT owned scratch path (unix sockets
  // cannot carry this worktree's long .artifacts paths). The durable
  // evidence lives under the owned .artifacts root above.
  fs.mkdirSync('/tmp/opencode', { recursive: true });
  const busDir = fs.mkdtempSync('/tmp/opencode/wi999-bus-');
  fs.chmodSync(busDir, 0o700);
  const runtimeDir = path.join(busDir, 'runtime');
  fs.mkdirSync(runtimeDir, { recursive: true });
  fs.chmodSync(runtimeDir, 0o700);

  const assertions = [];
  const exits = {};
  const say = (name, ok, detail) => {
    const shown = detail === undefined ? null : String(detail);
    assertions.push({ name, ok, detail: shown });
    console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${shown ? ` — ${shown}` : ''}`);
  };
  const results = {
    scope:
      'WI-999 native access journey: one real test-build window through 403, 401 and recovery on owned Xvfb + private bus',
    application: args.application,
    evidenceDir: evidence,
    busDir,
    attempts: [],
    stages: {},
    assertions,
    exits,
  };
  const resultPath = path.join(evidence, 'results.json');
  let exitCode = 1;
  let fixture = null;
  let group = null;
  let app = null;
  let stageFailed = null;
  try {
    // The loopback cluster: the healthy platform + healthy applications
    // baseline; the plans stay EMPTY throughout so the approvals walk
    // (WI-989's) is never duplicated here.
    fixture = await createFixture({
      applicationState: 'healthy',
      migrationPlanState: 'empty',
      platformState: 'ok',
    });
    const storeRoot = { root: fixture.root, store: fixture.storeRoot, data: fixture.dataRoot };

    // The driver group: owned display + the journey's OWN private bus.
    const addressFile = path.join(busDir, 'address');
    const busConf = path.join(busDir, 'bus.conf');
    writeBusConf(busDir, busConf);
    group = await startBusDriverGroup({
      log: path.join(evidence, 'driver.log'),
      addressFile,
      busConf,
      env: fixtureEnv(storeRoot, PASSWORD, runtimeDir),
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
    const owned = ownedAddressOf(rawAddress, busDir);
    if (owned.error !== undefined)
      throw new Error(`the owned bus address was refused: ${owned.error}`);
    say('the private bus address is the owned unix:path contract', true, owned.address);

    await awaitDriverReady(group);
    app = await startAppSession({
      application: args.application,
      fixture: { root: storeRoot.root, store: storeRoot.store, data: storeRoot.data },
      password: PASSWORD,
      group,
    });
    results.appBinary = app.application;
    results.appWrapper = app.wrapper;
    results.appPid = app.pid;
    console.log(`app pid ${app.pid} alive (wrapper ${app.wrapper})`);

    // Unlock: the smoke's accepted Enter path (the test-build's fake
    // authenticator answers the password form under the fixture env).
    const field = await app.find(LOCK_FIELD, COLD_START_BOUND);
    const lockTitle = await app.text(await app.find('h1.lock-title'));
    say(`lock title is ${LOCK_TITLE_TEXT}`, lockTitle === LOCK_TITLE_TEXT, lockTitle);
    if (lockTitle !== LOCK_TITLE_TEXT) throw new Error('unexpected lock screen');
    await app.typeText(field, PASSWORD);
    await app.enterUnlock(field);
    await app.gone(LOCK_SCREEN);
    say('the lock screen is gone after unlock (submitPath=enter)', true, 'enter');
    const targetsTitle = await app.text(await app.find('h1.page-title'));
    say(
      `Targets title is ${TARGETS_TITLE_TEXT}`,
      targetsTitle === TARGETS_TITLE_TEXT,
      targetsTitle,
    );

    // Open the target tab through the page's own button — an ordinary user
    // action, riding the same event path as every other click in this harness.
    const open = await app.find(`button[aria-label="Open ${TARGET}"]`);
    await app.query('POST', '/execute/sync', {
      script: 'arguments[0].click(); return true;',
      args: [{ [W3C_ELEMENT]: open }],
    });
    const openedAt = Date.now();
    results.openedAt = openedAt;

    const ledgers = () => ({
      platformReads: fixture.platformReads.slice(-4),
      applicationReads: fixture.applicationReads.slice(-4),
    });
    const viewOf = async () => {
      const probe = await app.query('POST', '/execute/sync', { script: PROBE_SCRIPT, args: [] });
      return JSON.parse(probe ?? '{}');
    };
    const tabOk = (view) =>
      Array.isArray(view.tabs) && view.tabs.length === 1 && view.tabs[0] === TARGET;
    const noOfflineWords = (view) => {
      const blob = JSON.stringify(view);
      return OFFLINE_WORDS.every((word) => !blob.includes(word));
    };

    // One stage = ledger gate (the fixture's LAST served reads name this
    // stage's phases) → one settle window → the view assertions, said once,
    // all-or-nothing; on a timeout every assertion is said FAILED against the
    // last seen view, the failure screenshot is kept, and the walk stops at
    // the FIRST gap (no later phase flip may bury it).
    const runStage = async (name, bound, ledgerOk, makeAssertions) => {
      try {
        await waitFor(
          async () => {
            const tail = ledgers();
            results.stages[name] = { ...(results.stages[name] ?? {}), ledgers: tail };
            return ledgerOk(tail);
          },
          bound,
          `the ${name} read ledgers`,
        );
      } catch {
        stageFailed = name;
        say(
          `the ${name} read ledgers reached the stage\u2019s phases`,
          false,
          JSON.stringify(ledgers()),
        );
        throw new Error(`the ${stageFailed} stage never reached its phases`);
      }
      await new Promise((resolve) => setTimeout(resolve, SETTLE_MS));
      let view = null;
      try {
        await waitFor(
          async () => {
            view = await viewOf();
            results.stages[name] = {
              ...(results.stages[name] ?? {}),
              view,
              ledgers: ledgers(),
            };
            return makeAssertions(view).every(([, ok]) => ok);
          },
          bound,
          `the ${name} view`,
        );
      } catch {
        stageFailed = name;
      }
      const list =
        view === null
          ? [[`the ${name} view was readable`, false, 'no view']]
          : makeAssertions(view);
      for (const [label, ok, detail] of list) say(label, ok, detail);
      if (view !== null) {
        await app
          .captureTo(path.join(evidence, `${name}.png`))
          .catch(() => console.log(`${name} screenshot unavailable`));
      }
      results.stages[name].appAlive = app.appAlive();
      if (stageFailed !== null) throw new Error(`the ${stageFailed} stage failed`);
    };

    // STAGE A — the trustworthy fresh baseline.
    await runStage(
      'baseline',
      BASELINE_BOUND,
      (tail) => {
        const platform = tail.platformReads.at(-1);
        return platform !== undefined && platform.state === 'ok';
      },
      (view) => [
        [
          'the Overview page is shown',
          (view.title ?? []).includes('Overview'),
          JSON.stringify(view.title),
        ],
        [
          `the selected tab is ${TARGET}\u2019s and only tab`,
          tabOk(view),
          JSON.stringify(view.tabs),
        ],
        [
          `the Platform card shows the fresh baseline marker version ${VERSION_BASELINE}`,
          typeof view.cards?.Platform === 'string' &&
            view.cards.Platform.includes('Current version') &&
            view.cards.Platform.includes(VERSION_BASELINE),
          view.cards?.Platform ?? 'no Platform card',
        ],
        [
          'the Backups card says Not enabled (the stack was really read)',
          view.cards?.Backups === 'Not enabled',
          view.cards?.Backups ?? 'no Backups card',
        ],
        [
          'the Applications card shows the healthy rollup',
          typeof view.cards?.Applications === 'string' &&
            view.cards.Applications.includes('No applications report problems or are held'),
          view.cards?.Applications ?? 'no Applications card',
        ],
        [
          'no access panel replaces the facts (reach reached)',
          (view.stateTitles ?? []).length === 0,
          JSON.stringify(view.stateTitles),
        ],
        [
          'the live cadence is on (the header polls)',
          (view.polling ?? []).some((line) => line.includes('Polling')),
          JSON.stringify(view.polling),
        ],
      ],
    );

    // STAGE B — platform-only 403: the fixture flips BOTH phases in memory
    // (no HTTP control route); the app's next real cycle localizes the
    // refusal into the platform cards while the surviving sections re-read.
    fixture.setPlatformState('forbidden');
    fixture.setApplicationState('held');
    results.forbiddenFlipAt = Date.now();
    await runStage(
      'forbidden',
      TRANSITION_BOUND,
      (tail) => {
        const platform = tail.platformReads.at(-1);
        const apps = tail.applicationReads.at(-1);
        return platform?.state === 'forbidden' && apps?.state === 'held';
      },
      (view) => [
        [
          'the Platform card localizes the 403 (its own "was not read" with the Forbidden words)',
          typeof view.cards?.Platform === 'string' &&
            view.cards.Platform.includes('was not read') &&
            view.cards.Platform.includes('Forbidden'),
          view.cards?.Platform ?? 'no Platform card',
        ],
        [
          'the Backups card localizes the same refusal (the stack is the section that failed)',
          typeof view.cards?.Backups === 'string' && view.cards.Backups.includes('unknown'),
          view.cards?.Backups ?? 'no Backups card',
        ],
        [
          `the surviving Applications section shows FRESH held data (${HELD_MESSAGE})`,
          typeof view.cards?.Applications === 'string' &&
            view.cards.Applications.includes(HELD_MESSAGE),
          view.cards?.Applications ?? 'no Applications card',
        ],
        [
          'the surviving Approvals section stays fresh (the plans still read)',
          typeof view.cards?.Approvals === 'string' &&
            view.cards.Approvals.includes('No plans are waiting for a decision'),
          view.cards?.Approvals ?? 'no Approvals card',
        ],
        [
          'the 403 is not an access state: no panel, no refused/offline words (B70)',
          (view.stateTitles ?? []).length === 0 &&
            !JSON.stringify(view).includes(REFUSED_WORD) &&
            noOfflineWords(view),
          JSON.stringify(view.stateTitles),
        ],
        [`the tab is still ${TARGET}\u2019s`, tabOk(view), JSON.stringify(view.tabs)],
      ],
    );

    // STAGE C — real 401: the whole page's cards are replaced by the
    // refused-credentials panel, never an offline classification.
    fixture.setPlatformState('unauthorized');
    results.unauthorizedFlipAt = Date.now();
    await runStage(
      'unauthorized',
      TRANSITION_BOUND,
      (tail) => tail.platformReads.at(-1)?.state === 'unauthorized',
      (view) => [
        [
          `the refused-credentials panel replaces the cards (${REFUSED_TITLE})`,
          (view.stateTitles ?? []).includes(REFUSED_TITLE),
          JSON.stringify(view.stateTitles),
        ],
        [
          'the panel carries the refused-credential guidance (the cached kubeconfig)',
          (view.stateTexts ?? []).some((line) => line.includes(REFUSED_GUIDANCE)),
          JSON.stringify(view.stateTexts),
        ],
        [
          'the panel\u2019s detail names Unauthorized (kubectl\u2019s own words), never offline words',
          (view.stateMetas ?? []).some((line) => line.includes('Unauthorized')) &&
            noOfflineWords(view),
          JSON.stringify(view.stateMetas),
        ],
        [
          'the normal fact cards are gone (no stale card survives the refusal)',
          view.cards !== undefined && Object.keys(view.cards).length === 0,
          JSON.stringify(Object.keys(view.cards ?? {})),
        ],
        [
          'the panel offers the ordinary actions (Retry, Run doctor)',
          (view.stateActions ?? []).includes('Retry') &&
            (view.stateActions ?? []).includes('Run doctor'),
          JSON.stringify(view.stateActions),
        ],
        [`the tab is still ${TARGET}\u2019s`, tabOk(view), JSON.stringify(view.tabs)],
      ],
    );

    // STAGE D — restore, in the SAME process and tab: the DISTINCT restored
    // marker version comes back fresh and the panel is gone.
    fixture.setPlatformState('ok-restored');
    fixture.setApplicationState('healthy');
    results.restoredFlipAt = Date.now();
    await runStage(
      'restored',
      TRANSITION_BOUND,
      (tail) => {
        const platform = tail.platformReads.at(-1);
        const apps = tail.applicationReads.at(-1);
        return platform?.state === 'ok-restored' && apps?.state === 'healthy';
      },
      (view) => [
        [
          `the Platform card shows the DISTINCT restored marker version ${VERSION_RESTORED}`,
          typeof view.cards?.Platform === 'string' &&
            view.cards.Platform.includes('Current version') &&
            view.cards.Platform.includes(VERSION_RESTORED) &&
            !view.cards.Platform.includes(VERSION_BASELINE),
          view.cards?.Platform ?? 'no Platform card',
        ],
        [
          'the Applications section is fresh again (the healthy rollup returned)',
          typeof view.cards?.Applications === 'string' &&
            view.cards.Applications.includes('No applications report problems or are held'),
          view.cards?.Applications ?? 'no Applications card',
        ],
        [
          'the access panel is gone in the same view',
          (view.stateTitles ?? []).length === 0,
          JSON.stringify(view.stateTitles),
        ],
        [
          'the Backups card reads the restored stack again (Not enabled)',
          view.cards?.Backups === 'Not enabled',
          view.cards?.Backups ?? 'no Backups card',
        ],
        [
          `the SAME tab is still ${TARGET}\u2019s (no restart)`,
          tabOk(view),
          JSON.stringify(view.tabs),
        ],
      ],
    );

    // The one process end-to-end: the pid the wrapper recorded is still the
    // alive app — recovery happened without a restart.
    say(
      `the app pid ${app.pid} is still the same live process`,
      app.pid === results.appPid && app.appAlive(),
      String(app.pid),
    );

    // Bounded route evidence: counts per (path, status) — headers/auth never.
    const counts = {};
    for (const route of fixture.routes) {
      const key = `${route.method} ${route.path} -> ${route.status}`;
      counts[key] = (counts[key] ?? 0) + 1;
    }
    results.routesSummary = counts;
    const ok = assertions.every((a) => a.ok);
    exitCode = ok ? 0 : 1;
    results.attempts.at(-1).result = ok ? 'passed' : 'assertions-failed';
  } catch (cause) {
    const entry = results.attempts.at(-1);
    if (entry && entry.result === undefined) entry.error = cause.message;
    console.error(cause.stack ?? String(cause));
    // Evidence BEFORE teardown: what the window actually showed.
    if (app) {
      try {
        await app.captureTo(path.join(evidence, 'failure.png'));
        console.log('failure screenshot saved');
      } catch {
        console.log('failure screenshot unavailable (session already gone)');
      }
    }
    exitCode = assertions.some((a) => !a.ok) ? 1 : 3;
  } finally {
    // Cleanup, measured: app session → group stop → app pid gone → fixture
    // root gone → bus dir gone.
    try {
      if (app) {
        const { sessionDeleted } = await app.close();
        exits.appSessionDelete = sessionDeleted === true;
      }
    } catch (cause) {
      exits.appSessionDelete = `error: ${cause.message}`;
    }
    if (group) {
      try {
        await stopGroup(group);
        exits.driverGroupStop = 'stopped';
      } catch (cause) {
        exits.driverGroupStop = `error: ${cause.message}`;
      }
    }
    if (app) {
      try {
        await waitFor(
          async () => {
            try {
              process.kill(app.pid, 0);
              return false;
            } catch (cause) {
              if (cause.code === 'ESRCH') return true;
              throw cause;
            }
          },
          20_000,
          `app pid ${app.pid} gone after cleanup`,
        );
        exits.appPidGone = true;
      } catch {
        exits.appPidGone = false;
      }
    }
    if (fixture) {
      try {
        await fixture.close();
        exits.fixtureClose = 'closed';
      } catch (cause) {
        exits.fixtureClose = `error: ${cause.message}`;
      }
    }
    try {
      fs.rmSync(busDir, { recursive: true, force: true });
      exits.busDirGone = !fs.existsSync(busDir);
    } catch {
      exits.busDirGone = false;
    }
    if (
      exitCode === 0 &&
      !(
        exits.appSessionDelete === true &&
        exits.driverGroupStop === 'stopped' &&
        exits.appPidGone === true &&
        exits.fixtureClose === 'closed' &&
        exits.busDirGone === true
      )
    ) {
      exitCode = 3;
      results.attempts.at(-1).result = 'cleanup-failed';
    }
    results.exits = exits;
    results.exit = exitCode;
    fs.writeFileSync(resultPath, `${JSON.stringify(results, null, 2)}\n`);
    const passed = assertions.filter((a) => a.ok).length;
    console.log(
      `journey ${exitCode === 0 ? 'PASSED' : 'FAILED'}: ${passed}/${assertions.length}, exit ${exitCode}`,
    );
    console.log(`exits: ${JSON.stringify(exits)}`);
    console.log(`evidence: ${evidence}`);
  }
  process.exit(exitCode);
}

await main();
