// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// WI-994 — the PROTECTED-STORE half of O-d1, on the SAME owned harness the
// WI-989 unlocked and WI-992 files-while-locked journeys proved
// (approval-bus/session.mjs's group + app session, fixture.mjs's loopback
// cluster, the wi989-bus notify-recorder):
//
//   owned Xvfb + owned private D-Bus   (one real test-build WebView session)
//   owned loopback cluster             (the WI-840/WI-845/WI-989 fixture)
//   owned notification service         (notify-recorder alone; the tray walk
//     is WI-989's and is not repeated here)
//
// The store BECOMES protected inside the walk, by the app's own real UI
// Protect path (D.4a §3.14): the Security page's Protect wizard — the lock
// password typed twice, the recovery key shown once, typed back, the run.
// The test-build's fast KDF fence (APPRAFTER_SANDBOX) keeps every derivation
// fast; the synthetic password is the one fixture password all three asks
// share (the fake OS auth at the cold start, the wizard's lock password, the
// store-secret unlock). The store's own secret never touches PAM, a keychain
// or the OS: on a protected store the app's field opens the vault (T75).
//
// The walk: unlock with the fake test-build auth; settle the count-zero
// baseline (one EMPTY MigrationPlanList read, a quiet recorder, no durable
// approval). Then the real Protect wizard; the page itself must say the
// store is protected (Stop protecting offered, "Secrets are encrypted"),
// and the fixture's own store root must show `secrets: locked` in store.yaml
// and the vault's directory entry — the protected fixture, never a locked
// window over a files store. LOCK FROM THE REAL SHELL — the sidebar's Lock
// item; the lock screen must be the STORE's (its "Target store …" line, the
// encrypted-at-rest footer). THEN, under the pause, the fixture flips IN
// MEMORY to one pending plan, and the journey watches one FULL otherwise-due
// poll interval: zero protected target reads in both fixture ledgers and
// zero Notify — a protected pause swallows the cycle (O-d1), where WI-992's
// files store kept polling. The unlock is the real store-secret field's
// Enter path; the catch-up read must land BEFORE the following ordinary
// interval could (bounded under the 60 s cadence), producing EXACTLY ONE
// generic Notify (the B100 target+count words) and ONE durable Inbox entry.
// One later unchanged cycle must stay deduped: still one Notify, one entry.
// The recovery key and the password are never written to evidence: the
// screenshots are taken only after the wizard closed, the results carry
// shapes and counts, never the secret bytes themselves.
//
// Usage (from desktop/, in the nix devshell — or `bash
// e2e/native/run-approval-journey.sh protected`):
//   bun e2e/native/approval-journey-protected.mjs --application <abs built binary>
//        [--bus-helper <abs wi989-bus>]
// Exits 0 passed · 1 assertion/scenario failure · 2 usage · 3 startup/cleanup failure.
// The walk STOPS at the first product failure (the stage's assertion throws;
// cleanup still runs and the true exit is captured in results.json).

import { spawn } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import {
  awaitDriverReady,
  fixtureEnv,
  LOCK_FIELD,
  LOCK_SCREEN,
  ownedAddressOf,
  readJsonl,
  startAppSession,
  startBusDriverGroup,
  stopBusRole,
  stopGroup,
  waitFor,
  writeBusConf,
} from './approval-bus/session.mjs';
import { createFixture } from './fixture.mjs';
import { decodeStore, snapshotRawStore } from './inbox-proof.mjs';
import { onPath } from './native-session.mjs';

const HERE = import.meta.dirname;
const BASE = path.join(HERE, '.artifacts'); // the shared owned fixture base
const PASSWORD = 'apprafter-native-journey-password'; // fixed synthetic fixture password
const TARGET = 'native-fixture';
const TOOLS = [
  'xvfb-run',
  'dbus-run-session',
  'dbus-daemon',
  'tauri-driver',
  'WebKitWebDriver',
  'kubectl',
];
const LOCK_TITLE_TEXT = 'AppRafter is locked';
const SECURITY_TITLE_TEXT = 'Security';
const PROTECT_PAGE_BUTTON = 'Protect…';
const STOP_PROTECT_BUTTON = 'Stop protecting…';
const PROTECT_ROW_LOCKED_SUB = 'Secrets are encrypted; unlocking opens them.';
const PROTECT_WIZARD_TITLE = 'Protect secrets';
const PROTECTED_FOOTER_TEXT = 'Clusters keep running. Credentials stay encrypted until you unlock.';
const STORE_LINE_PREFIX = 'Target store ';
const NOTICE_TITLE = 'Approval needed';
const NOTICE_BODY = `${TARGET}: 1 change waits for your approval`;
const ADDRESS_BOUND = 15_000;
const HELPER_BOUND = 10_000;
const COLD_START_BOUND = 90_000; // the first WebKitGTK paint under a fresh Xvfb
const BASELINE_BOUND = 150_000; // the app's first cycle: startup + one kubectl read
const SECURE_BOUND = 20_000; // the Security page after the footer's own item
const WIZARD_STEP_BOUND = 30_000; // one wizard step's own answer (the plan's check inside)
const PROTECT_RUN_BOUND = 120_000; // the run: the vault, the store file, the caches
const LOCK_APPEAR_BOUND = 20_000; // the lock screen after the Shell's own Lock item
const PAUSE_WATCH_MS = 75_000; // one FULL otherwise-due interval (the 60 s cadence) + margin
const PAUSE_TICK_MS = 1_000;
const CATCH_UP_BOUND = 40_000; // UNDER the ordinary 60 s spacing: the causal bound
const NOTIFY_BOUND = 30_000;
const NOOP_BOUND = 240_000; // the later cycle: the 60 s spacing + the read
const CADENCE_MS = 60_000; // the cycle's own max(start+60s, end+15s) spacing

function parseArgs(argv) {
  let application = null;
  let busHelper = path.join(HERE, '..', '..', 'target', 'wi989-journey', 'debug', 'wi989-bus');
  for (let i = 0; i < argv.length; i += 1) {
    if (argv[i] === '--application') [application, i] = [argv[i + 1] ?? null, i + 1];
    else if (argv[i]?.startsWith('--application=')) application = argv[i].slice(15);
    else if (argv[i] === '--bus-helper') [busHelper, i] = [argv[i + 1] ?? null, i + 1];
    else if (argv[i]?.startsWith('--bus-helper=')) busHelper = argv[i].slice(14);
    else return console.error(`unknown argument: ${argv[i]}`) || null;
  }
  for (const [name, file] of [
    ['--application', application],
    ['--bus-helper', busHelper],
  ]) {
    if (!file || !path.isAbsolute(file)) {
      console.error(
        `usage: bun e2e/native/approval-journey-protected.mjs --application <absolute built binary> [--bus-helper <absolute wi989-bus>] (${name} missing)`,
      );
      return null;
    }
    try {
      if (!fs.statSync(file).isFile()) throw new Error('not a regular file');
      fs.accessSync(file, fs.constants.X_OK);
    } catch (cause) {
      console.error(`${name} is not an executable file: ${file} (${cause.message})`);
      return null;
    }
  }
  return { application, busHelper };
}

/** What the page ACTUALLY shows, visible elements only (offsetParent non-null):
    the lock screen and its title, the store-secret form's own line, the lock
    footer's words, the open tabs, the panels, the page titles, and the
    Security page's protect row. */
async function visibleView(app) {
  const probe = await app.query('POST', '/execute/sync', {
    script: `const visible = (el) => !!(el && el.offsetParent !== null);
const texts = (sel) => [...document.querySelectorAll(sel)].filter(visible).map((e) => e.textContent.trim());
return JSON.stringify({
  lockPresent: [...document.querySelectorAll('main.lock-screen')].some(visible),
  lockTitle: texts('h1.lock-title')[0] ?? null,
  lockStore: texts('p.lock-store')[0] ?? null,
  lockFooter: texts('footer.lock-footer span')[0] ?? null,
  tabs: [...document.querySelectorAll('button[role="tab"]')]
    .filter(visible)
    .map((b) => b.getAttribute('aria-label')),
  panels: [...document.querySelectorAll('[id^="tabpanel-"]')].filter(visible).length,
  pageTitles: texts('h1.page-title'),
  pageSubs: texts('p.page-sub'),
  protectButtons: [...document.querySelectorAll('button')]
    .filter(visible)
    .map((b) => b.textContent.trim())
    .filter((t) => t.endsWith('protecting\u2026') || t === 'Protect\u2026'),
  rowSubs: texts('.row-sub'),
});`,
    args: [],
  });
  return JSON.parse(probe ?? '{}');
}

/** One click on the page's own event path: a visible element found by
    script, clicked in the page (never a synthetic NAVIGATE). Returns what
    the script answered ('clicked'), so a missing/disabled item is the
    journey's honest failure, not a silent skip. */
async function clickVisible(app, script) {
  return app.query('POST', '/execute/sync', { script, args: [] });
}

const CLICK_LOCK_ITEM = `const visible = (el) => !!(el && el.offsetParent !== null);
const label = (b) => { const span = b.querySelector('span.nav-label'); return span ? span.textContent.trim() : ''; };
const lock = [...document.querySelectorAll('button.footer-item')].filter(visible)
  .find((b) => label(b) === 'Lock');
if (!lock) return 'missing';
if (lock.disabled) return 'disabled';
lock.click();
return 'clicked';`;

const CLICK_SECURITY_ITEM = `const visible = (el) => !!(el && el.offsetParent !== null);
const label = (b) => { const span = b.querySelector('span.nav-label'); return span ? span.textContent.trim() : ''; };
const security = [...document.querySelectorAll('button.footer-item')].filter(visible)
  .find((b) => label(b) === 'Security');
if (!security) return 'missing';
if (security.disabled) return 'disabled';
security.click();
return 'clicked';`;

const CLICK_PROTECT_BUTTON = `const visible = (el) => !!(el && el.offsetParent !== null);
const button = [...document.querySelectorAll('button')].filter(visible)
  .find((b) => b.textContent.trim() === 'Protect\u2026');
if (!button) return 'missing';
if (button.disabled) return 'disabled';
button.click();
return 'clicked';`;

/** The wizard's visible state: the title, the current step's own name, the
    visible field labels, and the next button's label and enabled state. */
const WIZARD_PROBE = `const visible = (el) => !!(el && el.offsetParent !== null);
const wizard = [...document.querySelectorAll('form.wizard')].filter(visible)[0];
if (!wizard) return JSON.stringify({ wizard: false });
const current = [...wizard.querySelectorAll('li.stepper-step')]
  .filter((li) => li.getAttribute('data-state') === 'current')
  .map((li) =>
    li.textContent
      .replace(/^\\s*\\d+\\s*/, '') // the mark span's own number ("2Lock password")
      .replace(/\\s*\\(done\\)\\s*$/, '')
      .trim(),
  );
const labels = [...wizard.querySelectorAll('label.eyebrow')].filter(visible)
  .map((l) => l.textContent.trim());
const next = [...wizard.querySelectorAll('button[type="submit"]')].filter(visible)[0] ?? null;
return JSON.stringify({
  wizard: true,
  title: wizard.querySelector('.wizard-title')?.textContent.trim() ?? null,
  step: current[0] ?? null,
  fields: labels,
  nextLabel: next ? next.textContent.trim() : null,
  nextDisabled: next ? next.disabled : null,
});`;

/** Click the wizard's next button only under its expected label, enabled. */
const wizardNext = (app, want) =>
  clickVisible(
    app,
    `const visible = (el) => !!(el && el.offsetParent !== null);
const next = [...document.querySelectorAll('form.wizard button[type="submit"]')].filter(visible)[0];
if (!next) return 'missing';
const label = next.textContent.trim();
if (label !== ${JSON.stringify(want)}) return 'wrong-button: ' + label;
if (next.disabled) return 'disabled';
next.click();
return 'clicked';`,
  );

async function wizardStepOf(app) {
  const probe = await app.query('POST', '/execute/sync', { script: WIZARD_PROBE, args: [] });
  return JSON.parse(probe ?? '{}');
}

/** The visible field input under one wizard field label (the page's own
    TextField: label.eyebrow[for] → input). XPath through the driver's own
    /element endpoint, like the journeys' other finds. */
const wizardFieldXPath = (label) =>
  `//form[contains(@class,'wizard')]//label[normalize-space()='${label}']/following::input[1]`;

async function main() {
  const args = parseArgs(process.argv.slice(2));
  if (args === null) process.exit(2);
  const missing = TOOLS.filter((name) => !onPath(name));
  if (missing.length > 0)
    process.exit(console.error(`missing devshell tooling on PATH: ${missing.join(', ')}`) || 3);

  fs.mkdirSync(BASE, { recursive: true });
  fs.chmodSync(BASE, 0o700);
  const evidence = fs.mkdtempSync(path.join(BASE, 'journey-protected-'));
  fs.chmodSync(evidence, 0o700);
  // The bus socket's home sits on a SHORT owned scratch path: unix sockets
  // cannot carry this worktree's long .artifacts paths ("Socket name too
  // long", probe-verified). Distinct prefix from WI-989's and WI-992's so
  // the three journeys never share a scratch dir. Removed at cleanup.
  fs.mkdirSync('/tmp/apprafter-e2e', { recursive: true });
  const busDir = fs.mkdtempSync('/tmp/apprafter-e2e/wi994-bus-');
  fs.chmodSync(busDir, 0o700);
  const runtimeDir = path.join(busDir, 'runtime');
  fs.mkdirSync(runtimeDir, { recursive: true });
  fs.chmodSync(runtimeDir, 0o700);

  const assertions = [];
  const exits = {};
  const timing = {};
  const say = (name, ok, detail) => {
    const shown = detail === undefined ? null : String(detail);
    assertions.push({ name, ok, detail: shown });
    console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${shown ? ` — ${shown}` : ''}`);
    return ok;
  };
  /** A product requirement: recorded, printed, and FATAL on failure — the
      walk stops here (cleanup still runs in the finally below). */
  const must = (name, ok, detail) => {
    if (say(name, ok, detail)) return true;
    throw new Error(`product failure: ${name}${detail === undefined ? '' : ` — ${detail}`}`);
  };
  const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
  const results = {
    scope:
      'WI-994 protected-store journey: the real UI Protect path, one protected pause across a full due interval, one unlock catch-up, on owned Xvfb + private bus',
    application: args.application,
    busHelper: args.busHelper,
    evidenceDir: evidence,
    busDir,
    attempts: [],
    assertions,
    timing,
    exits,
  };
  const resultPath = path.join(evidence, 'results.json');
  let exitCode = 1;
  let fixture = null;
  let group = null;
  let app = null;
  let recorder = null;
  // While the wizard may still hold the recovery key on screen, no failure
  // screenshot is taken: the key must never land in a saved diagnostic.
  let wizardKeyExposed = false;
  const recorderFile = () => path.join(evidence, 'notify-recorder', 'notify-recorder.jsonl');
  const notifies = () => readJsonl(recorderFile()).filter((line) => line.kind === 'notify');
  const closes = () => readJsonl(recorderFile()).filter((line) => line.kind === 'close');

  try {
    // The loopback cluster: the held application phase (WI-845's accepted
    // default) and the known-empty MigrationPlanList baseline a later
    // approval is new against (WI-989's accepted default).
    fixture = await createFixture({ applicationState: 'held', migrationPlanState: 'empty' });
    const storeRoot = { root: fixture.root, store: fixture.storeRoot, data: fixture.dataRoot };

    // The driver group: owned display + the journey's OWN private bus + the
    // address file — exactly the WI-989 group shape.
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
    const address = owned.address;
    say('the private bus address is the owned unix:path contract', true, address);

    // The owned notification recorder, on THAT bus and nowhere else. The
    // tray-watcher is deliberately not started: the tray walk is WI-989's.
    const recorderArgv = [
      args.busHelper,
      'notify-recorder',
      '--address',
      address,
      '--evidence',
      path.join(evidence, 'notify-recorder'),
      '--ready',
      path.join(busDir, 'notify-recorder.ready'),
      '--stop',
      path.join(busDir, 'notify-recorder.stop'),
      '--click',
      path.join(busDir, 'click'),
    ];
    recorder = spawn(recorderArgv[0], recorderArgv.slice(1), {
      stdio: ['ignore', 'ignore', 'pipe'],
    });
    const helperErrors = [];
    recorder.stderr.on('data', (chunk) => helperErrors.push(`recorder: ${chunk}`));
    await waitFor(
      () => fs.existsSync(path.join(busDir, 'notify-recorder.ready')),
      HELPER_BOUND,
      'the owned recorder to own its bus name',
    );
    say('the owned recorder owns org.freedesktop.Notifications on the private bus', true, ':ready');

    // The driver itself, then the app session over it.
    await awaitDriverReady(group);
    app = await startAppSession({
      application: args.application,
      fixture: { root: storeRoot.root, store: storeRoot.store, data: storeRoot.data },
      password: PASSWORD,
      group,
    });
    results.appBinary = app.application;
    results.appPid = app.pid;
    console.log(`app pid ${app.pid} alive`);

    // Unlock the cold start: the WI-989 accepted Enter path (the test-build
    // fake auth on the FILES store — the store is not protected yet).
    const field = await app.find(LOCK_FIELD, COLD_START_BOUND);
    await app.typeText(field, PASSWORD);
    await app.enterUnlock(field);
    await app.gone(LOCK_SCREEN);
    timing.unlockedAt = Date.now();
    say('the lock screen is gone after the test-build unlock (submitPath=enter)', true, 'enter');

    // STAGE 1 — settle the count-zero baseline on the still-files store.
    await waitFor(
      () => fixture.migrationPlanReads.length >= 1,
      BASELINE_BOUND,
      'the first MigrationPlanList read through the real app',
    );
    timing.lastEmptyReadAt = Date.now(); // the last read the ledger saw BEFORE the pause
    await sleep(5_000); // the cycle's own commit
    const baselineReads = fixture.migrationPlanReads.slice();
    timing.baselineSettledAt = Date.now();
    must(
      'the baseline MigrationPlanList read was served EMPTY',
      baselineReads.length >= 1 && baselineReads[baselineReads.length - 1].state === 'empty',
      JSON.stringify(baselineReads),
    );
    must(
      'the baseline is quiet: the owned recorder received no Notify',
      notifies().length === 0,
      `${notifies().length} notifies`,
    );
    const baselineStore = decodeStore(fixture.dataRoot);
    const baselineApprovals =
      baselineStore === null
        ? []
        : baselineStore.entries.filter((entry) => entry.kind === 'approval');
    must(
      'the durable Inbox holds no approval at the baseline',
      baselineApprovals.length === 0,
      baselineStore === null ? 'no store file yet' : `${baselineApprovals.length} approval entries`,
    );

    // STAGE 2 — PROTECT through the app's own Security page: the footer's
    // Security item, the page's Protect wizard, five real steps. The store
    // becomes protected by production code only — no fixture seed, no JS
    // controller state.
    const securityClick = await clickVisible(app, CLICK_SECURITY_ITEM);
    must(
      'the Shell\u2019s Security item was clicked (the footer\u2019s own path)',
      securityClick === 'clicked',
      securityClick,
    );
    await waitFor(
      async () => {
        const view = await visibleView(app);
        return (view.pageTitles ?? []).includes(SECURITY_TITLE_TEXT);
      },
      SECURE_BOUND,
      'the Security page after the footer\u2019s own item',
    );
    const before = await visibleView(app);
    must(
      'the Security page offered Protect while the store was in files',
      (before.protectButtons ?? []).includes(PROTECT_PAGE_BUTTON),
      JSON.stringify({ buttons: before.protectButtons, subs: before.rowSubs }),
    );
    await app.captureTo(path.join(evidence, 'security-files-before-protect.png'));

    const protectClick = await clickVisible(app, CLICK_PROTECT_BUTTON);
    must(
      'the Security page\u2019s Protect item was clicked',
      protectClick === 'clicked',
      protectClick,
    );
    await waitFor(
      async () => {
        const wizard = await wizardStepOf(app);
        return wizard.wizard === true && wizard.title === PROTECT_WIZARD_TITLE;
      },
      WIZARD_STEP_BOUND,
      'the Protect wizard over the Security page',
    );

    // Step 1 — what it does; Continue.
    const step = await wizardStepOf(app);
    must('the wizard opened at its first step', step.step !== null, JSON.stringify(step));
    let clicked = await wizardNext(app, 'Continue');
    must('the wizard\u2019s first step continued', clicked === 'clicked', clicked);

    // Step 2 — the lock password twice (the synthetic fixture password,
    // checked by the plan; the derivation itself happens in the run).
    await waitFor(
      async () => {
        const wizard = await wizardStepOf(app);
        return wizard.step === 'Lock password' && (wizard.fields ?? []).includes('Lock password');
      },
      WIZARD_STEP_BOUND,
      'the wizard\u2019s lock-password step',
    );
    const passwordField = await app.findUsing(
      'xpath',
      wizardFieldXPath('Lock password'),
      WIZARD_STEP_BOUND,
    );
    await app.typeText(passwordField, PASSWORD);
    const repeatField = await app.findUsing(
      'xpath',
      wizardFieldXPath('Repeat the lock password'),
      WIZARD_STEP_BOUND,
    );
    await app.typeText(repeatField, PASSWORD);
    clicked = await wizardNext(app, 'Continue');
    must(
      'the wizard took the lock password (the plan\u2019s own check ran)',
      clicked === 'clicked',
      clicked,
    );

    // Step 3 — the recovery key shown once: read it from the page (its bytes
    // stay in the page and in the vault only — never in evidence), then the
    // real "I saved it" path (Rust stops copying; no Copy was ever clicked).
    await waitFor(
      async () => {
        const wizard = await wizardStepOf(app);
        return wizard.step === 'Recovery key';
      },
      WIZARD_STEP_BOUND,
      'the wizard\u2019s recovery-key step',
    );
    const keyElement = await app.find('figure.recovery-key', WIZARD_STEP_BOUND);
    wizardKeyExposed = true; // the key is on screen until the wizard closes
    const shownKey = await app.text(keyElement);
    must(
      'the wizard showed a recovery key in its two-line shape',
      /^APPRAFTER-RECOVERY-KEY-1\n/.test(shownKey) && shownKey.length > 60,
      'shape only: prefix line present, length hidden',
    );
    clicked = await wizardNext(app, 'I saved it');
    must(
      'the wizard\u2019s I-saved-it path ran (Rust stops copying)',
      clicked === 'clicked',
      clicked,
    );

    // Step 4 — the key typed back in full. The parse ignores whitespace, so
    // the display's line break rides as a space: never a form-submitting
    // Enter inside the wizard's own form.
    await waitFor(
      async () => {
        const wizard = await wizardStepOf(app);
        return wizard.step === 'Confirm the key';
      },
      WIZARD_STEP_BOUND,
      'the wizard\u2019s confirm step',
    );
    const confirmField = await app.findUsing(
      'xpath',
      wizardFieldXPath('Type the whole recovery key to confirm you saved it'),
      WIZARD_STEP_BOUND,
    );
    await app.typeText(confirmField, shownKey.replaceAll(/\s+/g, ' '));
    clicked = await wizardNext(app, 'Protect');
    must(
      'the wizard\u2019s Protect run started (Rust checked the typed key first)',
      clicked === 'clicked',
      clicked,
    );

    // Step 5 — the run. The wizard closes on its own outcome; the Security
    // page must then say the store is protected, in the page's own words.
    await waitFor(
      async () => {
        const view = await visibleView(app);
        return (
          (view.pageTitles ?? []).includes(SECURITY_TITLE_TEXT) &&
          (view.protectButtons ?? []).includes(STOP_PROTECT_BUTTON) &&
          !(await wizardStepOf(app)).wizard
        );
      },
      PROTECT_RUN_BOUND,
      'the run to end: the wizard closed and the page offers Stop protecting',
    );
    timing.protectedAt = Date.now();
    wizardKeyExposed = false; // the wizard is gone; the key is off the screen
    const after = await visibleView(app);
    must(
      'the Security page now says the secrets are protected (its own words)',
      (after.rowSubs ?? []).some((line) => line.includes(PROTECT_ROW_LOCKED_SUB)),
      JSON.stringify(after.rowSubs),
    );
    must(
      'the Security page now offers Stop protecting (mode locked)',
      (after.protectButtons ?? []).includes(STOP_PROTECT_BUTTON),
      JSON.stringify(after.protectButtons),
    );
    await app.captureTo(path.join(evidence, 'security-protected.png'));

    // The fixture-side proof of the protected store, from the store root the
    // fixture owns: store.yaml's TEXT (id, mode, slots — never a secret) and
    // the vault's DIRECTORY ENTRY only. The vault's bytes are never read.
    const storeYaml = fs.readFileSync(path.join(fixture.storeRoot, 'store.yaml'), 'utf8');
    fs.writeFileSync(path.join(evidence, 'store.yaml'), storeYaml, { mode: 0o600 });
    must(
      'the store\u2019s own store.yaml now says secrets: locked under an id',
      /secrets:\s*locked/.test(storeYaml) && /^id:\s*\S+$/m.test(storeYaml),
      storeYaml
        .split('\n')
        .filter((line) => /^(secrets|id|format):/.test(line))
        .join(' | '),
    );
    const vaultEntry = fs.statSync(path.join(fixture.storeRoot, 'vault')); // the entry only
    must(
      'the vault stands beside store.yaml (its directory entry; bytes never read)',
      vaultEntry.isFile() && vaultEntry.size > 0,
      `entry only: ${vaultEntry.size} bytes stat'd, content unread`,
    );
    timing.protectTookMs = timing.protectedAt - timing.baselineSettledAt;

    // STAGE 3 — LOCK FROM THE REAL SHELL: the sidebar's own Lock item, the
    // page's lock_now path (not a fixture shortcut, not a Rust-side push).
    const lockClick = await clickVisible(app, CLICK_LOCK_ITEM);
    must(
      'the real Shell\u2019s Lock item was clicked (the page\u2019s lock_now path)',
      lockClick === 'clicked',
      lockClick,
    );
    await waitFor(
      async () => {
        const view = await visibleView(app);
        return view.lockPresent === true && view.lockTitle === LOCK_TITLE_TEXT;
      },
      LOCK_APPEAR_BOUND,
      'the visible lock screen after the Shell\u2019s own lock',
    );
    timing.lockAt = Date.now();
    const lockedView = await visibleView(app);
    must(
      'the locked screen is the STORE\u2019S: its Target-store line stands',
      typeof lockedView.lockStore === 'string' &&
        lockedView.lockStore.startsWith(STORE_LINE_PREFIX),
      JSON.stringify({ lockStore: lockedView.lockStore }),
    );
    must(
      'the locked screen\u2019s footer says the credentials stay encrypted (mode locked)',
      lockedView.lockFooter === PROTECTED_FOOTER_TEXT,
      lockedView.lockFooter,
    );
    await app.captureTo(path.join(evidence, 'locked-store-screen.png'));

    // STAGE 4 — introduce one pending approval WHILE THE PROTECTED PAUSE
    // STANDS, then watch one FULL otherwise-due poll interval. The pause's
    // own cycle ran at the lock (the hook's (locked, protected) fact), so
    // its next due moment is within lockAt + the 60 s cadence — inside this
    // watch. A files store kept polling here (WI-992); a protected store
    // must show zero target reads and zero Notify across the whole window.
    fixture.setMigrationPlanState('pending');
    const readsAtLock = fixture.migrationPlanReads.length;
    const appReadsAtLock = fixture.applicationReads.length;
    const watch = [];
    const watchStart = Date.now();
    let breach = null;
    while (Date.now() - watchStart < PAUSE_WATCH_MS) {
      await sleep(PAUSE_TICK_MS);
      const sample = {
        at: Date.now(),
        planReads: fixture.migrationPlanReads.length,
        appReads: fixture.applicationReads.length,
        notifies: notifies().length,
      };
      if (sample.planReads !== readsAtLock || sample.appReads !== appReadsAtLock) {
        breach = { why: 'a protected target read during the pause', sample };
        watch.push(sample);
        break;
      }
      if (sample.notifies !== 0) {
        breach = { why: 'a Notify during the protected pause', sample };
        watch.push(sample);
        break;
      }
      watch.push(sample);
    }
    timing.pauseWatch = { start: watchStart, end: Date.now(), samples: watch.length };
    // What the journey itself SAW is kept apart from what is only INFERRED
    // about the scheduler: the app's internal deadline is never read — the
    // due moment inside the window is a bound derived from the observed lock
    // fact (the pause-entry cycle re-arms start+60 s at the lock) and the
    // observed cadence, never an app-internal figure.
    results.pause = {
      claim:
        'the protected pause swallowed every otherwise-due cycle: the ledgers stand at their at-lock counts and the recorder never received a Notify across one full cadence',
      observed: {
        watchStart,
        watchEnd: Date.now(),
        watchedMs: Date.now() - watchStart,
        tickMs: PAUSE_TICK_MS,
        samples: watch.length,
        lastEmptyReadAt: timing.lastEmptyReadAt,
        baselineSettledAt: timing.baselineSettledAt,
        lockAt: timing.lockAt,
        readsAtLock,
        appReadsAtLock,
        planLedger: fixture.migrationPlanReads,
        applicationLedger: fixture.applicationReads,
        notifies: notifies().length,
      },
      derived: {
        cadenceMs: CADENCE_MS,
        dueMomentUpperBound: timing.lockAt + CADENCE_MS,
        quietSince: timing.lastEmptyReadAt,
        note: "the lock fact and the 60 s cadence are observed; the pause-entry cycle re-arms its own start+60 s deadline, so a due moment falls inside the watched window — the app's internal deadline itself is never read",
      },
      breach,
    };
    must(
      'the protected pause held across one FULL otherwise-due interval: no protected target read',
      breach === null && fixture.migrationPlanReads.length === readsAtLock,
      breach === null
        ? `${watch.length} quiet samples over ${Date.now() - watchStart} ms (cadence ${CADENCE_MS} ms)`
        : JSON.stringify(breach),
    );
    must(
      'the protected pause held: the owned recorder received zero Notify',
      notifies().length === 0,
      `${notifies().length} notifies`,
    );
    snapshotRawStore(fixture.dataRoot, path.join(evidence, 'inbox-store-while-paused.json'));
    const pausedStore = decodeStore(fixture.dataRoot);
    const pausedApprovals = pausedStore?.entries.filter((entry) => entry.kind === 'approval') ?? [];
    must(
      'the durable Inbox still holds no approval after the whole paused interval',
      pausedApprovals.length === 0,
      pausedStore === null ? 'no store file yet' : `${pausedApprovals.length} approval entries`,
    );

    // STAGE 5 — the REAL UI unlock: the store-secret field's own Enter path
    // (T75: the field opens the vault; the OS is never asked). The catch-up
    // is bounded UNDER the ordinary spacing, so a pass cannot be the next
    // ordinary interval arriving by luck: the read is causally the unlock's.
    const field2 = await app.find(LOCK_FIELD);
    await app.typeText(field2, PASSWORD);
    await app.enterUnlock(field2);
    await app.gone(LOCK_SCREEN);
    timing.unlockedAgainAt = Date.now();
    say('the lock screen is gone after the store-secret unlock (submitPath=enter)', true, 'enter');
    const readsBeforeCatchUp = fixture.migrationPlanReads.length;
    await waitFor(
      () =>
        fixture.migrationPlanReads.length >= readsBeforeCatchUp + 1 &&
        fixture.migrationPlanReads[fixture.migrationPlanReads.length - 1].state === 'pending',
      CATCH_UP_BOUND,
      'the catch-up MigrationPlanList read through the real app',
    );
    timing.catchUpReadAt = Date.now();
    timing.catchUpLagMs = timing.catchUpReadAt - timing.unlockedAgainAt;
    const catchUp = {
      observed: {
        unlockedAt: timing.unlockedAgainAt,
        readAt: timing.catchUpReadAt,
        lagMs: timing.catchUpLagMs,
      },
      derived: {
        cadenceMs: CADENCE_MS,
        note: 'lag < cadence is the causal bound: the read answered the unlock\u2019s forced cycle, not the next ordinary deadline (the paused cycle before the unlock had re-armed its own +60 s)',
      },
    };
    results.catchUp = catchUp;
    must(
      'the catch-up read is the unlock\u2019s: it landed before the following ordinary interval could',
      timing.catchUpLagMs < CADENCE_MS,
      JSON.stringify(catchUp),
    );
    must(
      'the catch-up read found the pending plan',
      fixture.migrationPlanReads[fixture.migrationPlanReads.length - 1].state === 'pending',
      JSON.stringify(fixture.migrationPlanReads.slice(-2)),
    );

    // EXACTLY ONE generic Notify, for this target, with the B100 words.
    await waitFor(
      () => notifies().length >= 1,
      NOTIFY_BOUND,
      'the approval Notify on the owned bus',
    );
    timing.notifyAt = Date.now();
    const notice = notifies()[0];
    must(
      'the owned recorder received EXACTLY ONE Notify',
      notifies().length === 1,
      `${notifies().length} notifies`,
    );
    must(
      `the notice's summary is ${NOTICE_TITLE}`,
      notice?.summary === NOTICE_TITLE,
      notice?.summary,
    );
    must(
      `the notice's body is the generic target/count words: ${NOTICE_BODY}`,
      notice?.body === NOTICE_BODY,
      notice?.body,
    );
    must(
      'the notice carries the tracked-show marker (the default action)',
      JSON.stringify(notice?.actions) === JSON.stringify(['default', '']),
      JSON.stringify(notice?.actions),
    );
    must(
      'the notice names a real sender, never the recorder itself',
      typeof notice?.sender === 'string' && notice.sender.startsWith(':'),
      notice?.sender,
    );
    must(
      'the notice id answers fresh (replaces_id 0)',
      notice?.replaces_id === 0,
      String(notice?.replaces_id),
    );

    // The ONE durable approval, written by the catch-up cycle, still unread.
    snapshotRawStore(fixture.dataRoot, path.join(evidence, 'inbox-store-after-catch-up.json'));
    const catchUpStore = decodeStore(fixture.dataRoot);
    const catchUpApprovals =
      catchUpStore?.entries.filter((entry) => entry.kind === 'approval') ?? [];
    must(
      'the durable Inbox holds EXACTLY ONE approval for this target',
      catchUpApprovals.length === 1 && catchUpApprovals[0]?.eventTarget === TARGET,
      `${catchUpApprovals.length} approval entries`,
    );
    must(
      'the entry is still unread (a waiting decision)',
      catchUpApprovals.length === 1 && catchUpApprovals[0]?.read === false,
      JSON.stringify(catchUpApprovals.map((entry) => entry.read)),
    );
    await app.captureTo(path.join(evidence, 'unlocked-after-catch-up.png'));

    // STAGE 6 — one later unchanged cycle: the pending list re-read through
    // this same app must stay deduped — still one Notify, still one entry.
    const readsBeforeNoop = fixture.migrationPlanReads.length;
    await waitFor(
      () =>
        fixture.migrationPlanReads.length >= readsBeforeNoop + 1 &&
        fixture.migrationPlanReads[fixture.migrationPlanReads.length - 1].state === 'pending',
      NOOP_BOUND,
      'the later unchanged pending read through the real app',
    );
    must(
      'the later cycle read the unchanged pending list',
      true,
      JSON.stringify(fixture.migrationPlanReads.slice(-2)),
    );
    must(
      'the whole session delivered EXACTLY ONE total Notify (deduped across pause and catch-up)',
      notifies().length === 1,
      `${notifies().length} notifies`,
    );
    must(
      'nothing closed the notice through the whole session',
      closes().length === 0,
      `${closes().length} closes`,
    );
    snapshotRawStore(fixture.dataRoot, path.join(evidence, 'inbox-store-final.json'));
    const finalStore = decodeStore(fixture.dataRoot);
    const finalApprovals = finalStore?.entries.filter((entry) => entry.kind === 'approval') ?? [];
    must(
      'the durable Inbox still holds EXACTLY ONE approval for this target',
      finalApprovals.length === 1 && finalApprovals[0]?.eventTarget === TARGET,
      `${finalApprovals.length} approval entries`,
    );

    results.helperErrors = helperErrors.join('');
    const ok = assertions.every((a) => a.ok);
    exitCode = ok ? 0 : 1;
    results.attempts.at(-1).result = ok ? 'passed' : 'assertions-failed';
  } catch (cause) {
    const entry = results.attempts.at(-1);
    if (entry && entry.result === undefined) entry.error = cause.message;
    console.error(cause.stack ?? String(cause));
    if (app && !wizardKeyExposed) {
      try {
        await app.captureTo(path.join(evidence, 'failure.png'));
        console.log('failure screenshot saved');
      } catch {
        console.log('failure screenshot unavailable (session already gone)');
      }
    } else if (wizardKeyExposed) {
      // The wizard may still hold the recovery key on screen: no screenshot.
      console.log('failure screenshot withheld: the wizard\u2019s recovery key may be on screen');
      results.screenshotWithheld = 'wizard recovery key possibly visible';
    }
    exitCode = assertions.some((a) => !a.ok) ? 1 : 3;
  } finally {
    // Cleanup, measured: app session → recorder stop → group stop → app pid
    // gone → fixture root gone → bus dir gone.
    try {
      if (app) {
        const { sessionDeleted } = await app.close();
        exits.appSessionDelete = sessionDeleted === true;
      }
    } catch (cause) {
      exits.appSessionDelete = `error: ${cause.message}`;
    }
    if (recorder)
      exits.recorderStop = await stopBusRole(recorder, path.join(busDir, 'notify-recorder.stop'));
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
        exits.recorderStop === 'exit 0' &&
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
    console.log(`timing: ${JSON.stringify(timing)}`);
    console.log(`evidence: ${evidence}`);
  }
  process.exit(exitCode);
}

await main();
