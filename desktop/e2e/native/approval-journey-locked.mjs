// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// WI-992 — the FILES-WHILE-LOCKED half of O-d1, on the SAME owned harness the
// WI-989 unlocked journey proved (approval-bus/session.mjs's group + app
// session, fixture.mjs's loopback cluster, the wi989-bus notify-recorder):
//
//   owned Xvfb + owned private D-Bus   (one real test-build WebView session)
//   owned loopback cluster             (the WI-840/WI-845/WI-989 fixture, a
//     synthetic FILES store: no credentials.yaml, no age fields — never a
//     protected store, never a real owner environment)
//   owned notification service         (notify-recorder alone: the tray walk
//     is WI-989's and is not repeated here)
//
// The walk: unlock with the fake test-build auth; settle the count-zero
// baseline (one EMPTY MigrationPlanList read, a quiet recorder, no durable
// approval); LOCK FROM THE REAL SHELL — the sidebar's own Lock item, the
// page's lock_now path; the lock UI must be VISIBLE. THEN, while the lock
// screen stands, the fixture flips IN MEMORY to one pending plan. A files
// store's cycle stays admitted under the lock (owner O-d1), so the app's own
// post-lock poll reads it: EXACTLY ONE generic Notify (the B100 target+count
// words) and the durable Inbox entry written while locked. The notice's REAL
// default click (one ActionInvoked for the actual issued id) must leave the
// locked WebView ON THE LOCK SCREEN — no tab, no panel, no queued target —
// with the entry still unread. After the explicit test-build unlock the
// unlocked shell shows Targets with NO tab for the target (nothing the
// locked click queued fired), and the bell's persistent Inbox row opens THAT
// target's Approvals section through the page's own openEntry — the REAL D.7
// list now (WI-1188: the placeholder words died with the placeholder), where
// the walk clicks the waiting row's exact-address button and asserts the
// real card: identity, scope, the app-scope reject-refusal with the webhook
// rule VERBATIM, the trigger's available hash, the risk facts, the whole
// change set and the steps; on the wire, the point GET went to exactly that
// address, the terminal twin never, and the whole session wrote nothing
// (GETs only). One later
// unchanged cycle must still leave exactly one Notify and one entry. A
// visible system banner is never claimed: the evidence is the owned
// recorder's bytes and the actual WebView's DOM. No live clusters, PAM,
// providers, host desktop or network beyond the owned loopback listener.
//
// Usage (from desktop/, in the nix devshell — or `bash
// e2e/native/run-approval-journey.sh locked`):
//   bun e2e/native/approval-journey-locked.mjs --application <abs built binary>
//        [--bus-helper <abs wi989-bus>]
// Exits 0 passed · 1 assertion/scenario failure · 2 usage · 3 startup/cleanup failure.

import { spawn, spawnSync } from 'node:child_process';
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
const TARGETS_TITLE_TEXT = 'Open a cluster';
const APPROVALS_TITLE_TEXT = 'Approvals';
// WI-1188 — the real D.7 card the walk must land on after the row's own
// open. The placeholder words ('Approvals arrive in D.7.' and the
// `apprafter target use` hint) died with the placeholder section. The
// fixture (e2e/native/fixture.mjs) holds ONE waiting application-scope plan
// at shop/shop-1 beside a TERMINAL twin of the same name at shop-alt/shop-1
// — the twin is dropped from the notifier's pending set, so the D.5
// exactly-one-notify contract under the lock stands — and answers the
// exact-address point GET and nothing looser.
const PLAN_NAMESPACE = 'shop';
const PLAN_NAME = 'shop-1';
const PLAN_ADDRESS = `${PLAN_NAMESPACE}/${PLAN_NAME}`;
const TWIN_NAMESPACE = 'shop-alt';
const PLAN_COLLECTION_PATH = '/apis/apprafter.io/v1alpha1/migrationplans';
const PLAN_POINT_PATH = `/apis/apprafter.io/v1alpha1/namespaces/${PLAN_NAMESPACE}/migrationplans/${PLAN_NAME}`;
const TWIN_POINT_PATH = `/apis/apprafter.io/v1alpha1/namespaces/${TWIN_NAMESPACE}/migrationplans/${PLAN_NAME}`;
// The waiting plan's own synthetic facts (verbatim fixture bytes).
const FIXTURE_TIME_MARK = '2026-01-01T00:00:00Z';
const APPROVED_SPEC_HASH =
  'sha256:0f2c7a9f01d53b8e6a4c6f0b9d2e5a8c1f4b7d0e3a6c9f2b5e8d1a4c7f0b3e6d';
const NO_PHASE_WORDS = 'pending-approval';
const REJECT_HEADING = 'Reject is refused for application scope — what to do instead';
// The admission webhook's application-scope rule, verbatim — the words the
// plan page quotes as guidance (PlanDetailScreen's APPLICATION_REJECT_RULE,
// operator/admission-webhook/src/validator_migrationplan.rs).
const APPLICATION_REJECT_RULE =
  'application-scope MigrationPlans cannot be rejected; revert the Git commit in your application repo and let the Application reconciler supersede this plan (ADR 0027)';
// The two recorded changes' cells: the whole rows the card's table shows,
// including the explicit `null` half and the second change's `0` severity.
const CHANGE_CELL_WORDS = [
  'DatabaseColumnDrop',
  'orders.legacy_note',
  'destructive',
  '2',
  'text',
  'null',
  'DatabaseIndexCreate',
  'orders.placed_at',
  'additive',
  '0',
];
const NOTICE_TITLE = 'Approval needed';
const NOTICE_BODY = `${TARGET}: 1 change waits for your approval`;
const W3C_ELEMENT = 'element-6066-11e4-a52e-4f735466cecf';
const ADDRESS_BOUND = 15_000;
const HELPER_BOUND = 10_000;
const COLD_START_BOUND = 90_000; // the first WebKitGTK paint under a fresh Xvfb
const BASELINE_BOUND = 150_000; // the app's first cycle: startup + one kubectl read
const LOCK_APPEAR_BOUND = 20_000; // the lock screen after the Shell's own Lock item
const PENDING_BOUND = 200_000; // the next cycle: the 60 s spacing + the read
const NOTIFY_BOUND = 30_000;
const CLICK_BOUND = 10_000;
const OPEN_BOUND = 60_000; // the row open's own read + the drill-in's point GET
const DETAIL_BOUND = 30_000; // the exact-plan point GET and the card's render
const NOOP_BOUND = 240_000; // the later cycle: the 60 s spacing + the read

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
        `usage: bun e2e/native/approval-journey-locked.mjs --application <absolute built binary> [--bus-helper <absolute wi989-bus>] (${name} missing)`,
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
    the lock screen and its title, the open tabs, the panels, the page titles. */
async function visibleView(app) {
  const probe = await app.query('POST', '/execute/sync', {
    script: `const visible = (el) => !!(el && el.offsetParent !== null);
const texts = (sel) => [...document.querySelectorAll(sel)].filter(visible).map((e) => e.textContent.trim());
return JSON.stringify({
  lockPresent: [...document.querySelectorAll('main.lock-screen')].some(visible),
  lockTitle: texts('h1.lock-title')[0] ?? null,
  tabs: [...document.querySelectorAll('button[role="tab"]')]
    .filter(visible)
    .map((b) => b.getAttribute('aria-label')),
  panels: [...document.querySelectorAll('[id^="tabpanel-"]')].filter(visible).length,
  pageTitles: texts('h1.page-title'),
});`,
    args: [],
  });
  return JSON.parse(probe ?? '{}');
}

/** One click on the page's own event path: a visible element found by
    selector, clicked in the page (never a synthetic NAVIGATE). Returns what
    the script answered ('clicked'), so a missing/disabled item is the
    journey's honest failure, not a silent skip. */
async function clickVisible(app, script) {
  const answer = await app.query('POST', '/execute/sync', { script, args: [] });
  return answer;
}

/** The worktree's HEAD: the product code this walk exercised (the harness
    files themselves are the working tree, not that commit). */
function gitSha() {
  const ran = spawnSync('git', ['rev-parse', 'HEAD'], {
    cwd: path.join(HERE, '..', '..'),
    encoding: 'utf8',
  });
  return ran.status === 0 ? ran.stdout.trim() : `unavailable: ${String(ran.stderr).trim()}`;
}

/** What the shown tab's panel ACTUALLY renders — visible elements only (a
    hidden Activity view keeps its DOM and display:none makes offsetParent
    null there): the selected tabs, the page title(s), the nav, the section
    headings, every code value, the verbatim quotes, the read-only notes,
    the table cells and the panel's whole words. */
async function visiblePanelView(app) {
  const probe = await app.query('POST', '/execute/sync', {
    script: `const visible = (el) => !!(el && el.offsetParent !== null);
const texts = (sel, root = document) => [...root.querySelectorAll(sel)].filter(visible).map((e) => e.textContent.trim());
const tabs = [...document.querySelectorAll('button[role="tab"][aria-selected="true"]')]
  .filter(visible)
  .map((b) => b.getAttribute('aria-label'));
const panel = [...document.querySelectorAll('[id^="tabpanel-"]')].filter(visible)[0] ?? null;
const detailPane = panel === null ? null : [...panel.querySelectorAll('.approvals-detail-pane')].filter(visible)[0] ?? null;
const queueItems = panel === null ? [] : [...panel.querySelectorAll('nav[aria-label="Migration plans"] button.approvals-item')]
  .filter(visible)
  .map((b) => ({ label: b.getAttribute('aria-label'), text: b.textContent.trim() }));
return JSON.stringify({
  selectedTabs: tabs,
  titles: texts('[id^="tabpanel-"] h1.page-title'),
  navCurrent: texts('button[aria-current="page"]'),
  queueItems,
  detailTitle: detailPane === null ? null : texts('.approvals-detail-title', detailPane)[0] ?? null,
  detailTitles:
    detailPane === null
      ? []
      : [...detailPane.querySelectorAll('[title]')].filter(visible).map((e) => e.getAttribute('title') ?? ''),
  h2s: detailPane === null ? [] : texts('h2', detailPane),
  calloutTitles: detailPane === null ? [] : texts('.callout-title', detailPane),
  codes: detailPane === null ? [] : texts('code', detailPane),
  quotes: detailPane === null ? [] : texts('blockquote', detailPane),
  notes: detailPane === null ? [] : texts('p[role="note"]', detailPane),
  buttons: detailPane === null ? [] : texts('button', detailPane),
  cells: detailPane === null ? [] : texts('td', detailPane),
  detailText: detailPane === null ? '' : detailPane.textContent,
  panelText: panel === null ? null : panel.textContent,
});`,
    args: [],
  });
  return JSON.parse(probe ?? '{}');
}

async function main() {
  const args = parseArgs(process.argv.slice(2));
  if (args === null) process.exit(2);
  const missing = TOOLS.filter((name) => !onPath(name));
  if (missing.length > 0)
    process.exit(console.error(`missing devshell tooling on PATH: ${missing.join(', ')}`) || 3);

  fs.mkdirSync(BASE, { recursive: true });
  fs.chmodSync(BASE, 0o700);
  const evidence = fs.mkdtempSync(path.join(BASE, 'journey-locked-'));
  fs.chmodSync(evidence, 0o700);
  // The bus socket's home sits on a SHORT owned scratch path: unix sockets
  // cannot carry this worktree's long .artifacts paths ("Socket name too
  // long", probe-verified). Distinct prefix from WI-989's so the two
  // journeys never share a scratch dir. Removed at cleanup.
  fs.mkdirSync('/tmp/apprafter-e2e', { recursive: true });
  const busDir = fs.mkdtempSync('/tmp/apprafter-e2e/wi992-bus-');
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
  };
  const results = {
    scope:
      'WI-992 files-while-locked journey (WI-1188 walks on to the real plan card): one real test-build window, locked, on owned Xvfb + private bus',
    application: args.application,
    busHelper: args.busHelper,
    // Attribution: the PRODUCT code is the worktree's HEAD below; the HARNESS
    // is these working-tree files, which belong to no commit.
    harness: 'e2e/native/approval-journey-locked.mjs + e2e/native/fixture.mjs (working tree)',
    productSha: gitSha(),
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
  const recorderFile = () => path.join(evidence, 'notify-recorder', 'notify-recorder.jsonl');
  const notifies = () => readJsonl(recorderFile()).filter((line) => line.kind === 'notify');
  const closes = () => readJsonl(recorderFile()).filter((line) => line.kind === 'close');
  const invoked = () => readJsonl(recorderFile()).filter((line) => line.kind === 'action-invoked');
  try {
    // The loopback cluster: the known-empty baseline and the held application
    // phase (WI-845's accepted default). The store is the fixture's synthetic
    // FILES store — never a protected one.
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

    // Unlock: the WI-989 accepted Enter path (the test-build fake auth).
    const field = await app.find(LOCK_FIELD, COLD_START_BOUND);
    await app.typeText(field, PASSWORD);
    await app.enterUnlock(field);
    await app.gone(LOCK_SCREEN);
    timing.unlockedAt = Date.now();
    say('the lock screen is gone after the test-build unlock (submitPath=enter)', true, 'enter');

    // STAGE 1 — settle the count-zero baseline on the synthetic files store.
    await waitFor(
      () => fixture.migrationPlanReads.length >= 1,
      BASELINE_BOUND,
      'the first MigrationPlanList read through the real app',
    );
    await new Promise((resolve) => setTimeout(resolve, 5_000)); // the cycle's own commit
    const baselineReads = fixture.migrationPlanReads.slice();
    say(
      'the baseline MigrationPlanList read was served EMPTY',
      baselineReads.length >= 1 && baselineReads[baselineReads.length - 1].state === 'empty',
      JSON.stringify(baselineReads),
    );
    say(
      'the baseline is quiet: the owned recorder received no Notify',
      notifies().length === 0,
      `${notifies().length} notifies`,
    );
    const baselineStore = decodeStore(fixture.dataRoot);
    const baselineApprovals =
      baselineStore === null
        ? []
        : baselineStore.entries.filter((entry) => entry.kind === 'approval');
    say(
      'the durable Inbox holds no approval at the baseline',
      baselineApprovals.length === 0,
      baselineStore === null ? 'no store file yet' : `${baselineApprovals.length} approval entries`,
    );

    // STAGE 2 — LOCK FROM THE REAL SHELL: the sidebar's own Lock item, the
    // page's lock_now path (not a fixture shortcut, not a Rust-side push).
    const lockClick = await clickVisible(
      app,
      `const visible = (el) => !!(el && el.offsetParent !== null);
const label = (b) => { const span = b.querySelector('span.nav-label'); return span ? span.textContent.trim() : ''; };
const lock = [...document.querySelectorAll('button.footer-item')].filter(visible)
  .find((b) => label(b) === 'Lock');
if (!lock) return 'missing';
if (lock.disabled) return 'disabled';
lock.click();
return 'clicked';`,
    );
    say(
      'the real Shell\u2019s Lock item was clicked (the page\u2019s lock_now path)',
      lockClick === 'clicked',
      lockClick,
    );
    if (lockClick !== 'clicked')
      throw new Error(`the Shell's Lock item did not click: ${lockClick}`);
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
    say(
      `the lock UI is VISIBLE with its title ${LOCK_TITLE_TEXT}`,
      lockedView.lockPresent === true && lockedView.lockTitle === LOCK_TITLE_TEXT,
      JSON.stringify(lockedView),
    );

    // STAGE 3 — introduce one pending approval WHILE THE LOCK STANDS: the
    // fixture flips IN MEMORY; the app's own post-lock poll reads it (a
    // files store's cycle stays admitted, O-d1).
    fixture.setMigrationPlanState('pending');
    const baselineReadCount = baselineReads.length;
    await waitFor(
      () =>
        fixture.migrationPlanReads.length >= baselineReadCount + 1 &&
        fixture.migrationPlanReads[fixture.migrationPlanReads.length - 1].state === 'pending',
      PENDING_BOUND,
      'the pending MigrationPlanList read through the real app while locked',
    );
    timing.pendingReadAt = Date.now();
    const underLockView = await visibleView(app);
    say(
      'the poll that read the pending plan ran while the lock UI was still visible',
      underLockView.lockPresent === true &&
        underLockView.lockTitle === LOCK_TITLE_TEXT &&
        timing.pendingReadAt > timing.lockAt,
      JSON.stringify({ view: underLockView, at: timing.pendingReadAt, lockAt: timing.lockAt }),
    );

    // EXACTLY ONE generic Notify, for this target, with the B100 words.
    await waitFor(
      () => notifies().length >= 1,
      NOTIFY_BOUND,
      'the approval Notify on the owned bus',
    );
    timing.notifyAt = Date.now();
    const notice = notifies()[0];
    say(
      'the owned recorder received EXACTLY ONE Notify',
      notifies().length === 1,
      `${notifies().length} notifies`,
    );
    say(
      `the notice's summary is ${NOTICE_TITLE}`,
      notice?.summary === NOTICE_TITLE,
      notice?.summary,
    );
    say(
      `the notice's body is the generic target/count words: ${NOTICE_BODY}`,
      notice?.body === NOTICE_BODY,
      notice?.body,
    );
    say(
      'the notice carries the tracked-show marker (the default action)',
      JSON.stringify(notice?.actions) === JSON.stringify(['default', '']),
      JSON.stringify(notice?.actions),
    );
    say(
      'the notice names a real sender, never the recorder itself',
      typeof notice?.sender === 'string' && notice.sender.startsWith(':'),
      notice?.sender,
    );
    say(
      'the notice id answers fresh (replaces_id 0)',
      notice?.replaces_id === 0,
      String(notice?.replaces_id),
    );
    const noticeId = notice?.id;
    if (typeof noticeId !== 'number') throw new Error(`the notice id is not a number: ${noticeId}`);

    // The durable entry was written WHILE LOCKED, still unread.
    snapshotRawStore(fixture.dataRoot, path.join(evidence, 'inbox-store-while-locked.json'));
    const lockedStore = decodeStore(fixture.dataRoot);
    const lockedApprovals = lockedStore?.entries.filter((entry) => entry.kind === 'approval') ?? [];
    say(
      'the durable Inbox holds the approval for this target, written while locked',
      lockedApprovals.length === 1 && lockedApprovals[0]?.eventTarget === TARGET,
      `${lockedApprovals.length} approval entries`,
    );
    say(
      'the entry is still unread under the lock (a waiting decision)',
      lockedApprovals.length === 1 && lockedApprovals[0]?.read === false,
      JSON.stringify(lockedApprovals.map((entry) => entry.read)),
    );

    // STAGE 4 — the REAL click on the ACTUAL notice id while locked: the
    // recorder plays the notification server's ActionInvoked.
    fs.writeFileSync(path.join(busDir, 'click'), `click ${noticeId}\n`, { mode: 0o600 });
    await waitFor(
      () => invoked().length >= 1,
      CLICK_BOUND,
      'the ActionInvoked signal on the owned bus',
    );
    timing.clickAt = Date.now();
    say(
      'the owned server sent exactly one ActionInvoked for the clicked id',
      invoked().length === 1 && invoked()[0].id === noticeId,
      `wanted id ${noticeId}: ${JSON.stringify(invoked())}`,
    );
    const afterClickView = await visibleView(app);
    say(
      'the locked WebView REMAINED on the lock screen after the click',
      afterClickView.lockPresent === true && afterClickView.lockTitle === LOCK_TITLE_TEXT,
      JSON.stringify(afterClickView),
    );
    say(
      'the locked WebView received no target: no visible tab or panel after the click',
      (afterClickView.tabs ?? []).length === 0 && (afterClickView.panels ?? 0) === 0,
      JSON.stringify({ tabs: afterClickView.tabs, panels: afterClickView.panels }),
    );
    await app.captureTo(path.join(evidence, 'locked-after-click.png'));

    // STAGE 5 — the explicit test-build unlock. Nothing the locked click did
    // may route: the unlocked shell shows Targets with NO tab for the target.
    const field2 = await app.find(LOCK_FIELD);
    await app.typeText(field2, PASSWORD);
    await app.enterUnlock(field2);
    await app.gone(LOCK_SCREEN);
    timing.unlockedAgainAt = Date.now();
    say('the lock screen is gone after the explicit unlock (submitPath=enter)', true, 'enter');
    const unlockedView = await visibleView(app);
    say(
      `the unlocked shell shows ${TARGETS_TITLE_TEXT}`,
      (unlockedView.pageTitles ?? []).includes(TARGETS_TITLE_TEXT),
      JSON.stringify(unlockedView.pageTitles),
    );
    const routedTab = unlockedView.tabs ?? [];
    say(
      'no target was queued by the locked click: no tab for the issuing target after unlock',
      !routedTab.includes(TARGET),
      JSON.stringify(routedTab),
    );
    await app.captureTo(path.join(evidence, 'unlocked-targets.png'));

    // STAGE 6 — the NORMAL UI opens the persistent Inbox row: the bell, the
    // row, the row's own openEntry. No NAVIGATE is replayed from the lock.
    // The open lands on the REAL D.7 list; the walk then clicks the waiting
    // row's exact-address button and observes the real card.
    const bell = await app.find('button[aria-label^="Notifications"]');
    await app.query('POST', '/execute/sync', {
      script: 'arguments[0].click(); return true;',
      args: [{ [W3C_ELEMENT]: bell }],
    });
    const row = await app.find(`.inbox-row[data-kind="approval"][data-target="${TARGET}"]`);
    const rowTitle = await app.text(row);
    say(
      `the persistent Inbox row shows the approval for ${TARGET}`,
      rowTitle.includes(`Approval needed on ${TARGET}`),
      rowTitle,
    );
    const rowClick = await clickVisible(
      app,
      `const visible = (el) => !!(el && el.offsetParent !== null);
const row = [...document.querySelectorAll('.inbox-row[data-kind="approval"][data-target="${TARGET}"]')]
  .find(visible);
if (!row) return 'missing';
const main = row.querySelector('button.inbox-row-main');
if (!main || main.disabled) return 'no-open';
main.click();
return 'clicked';`,
    );
    say(
      'the Inbox row\u2019s own Open button was clicked (the page\u2019s openEntry path)',
      rowClick === 'clicked',
      rowClick,
    );

    // The open's landing: the REAL all-phase list, with the waiting plan's
    // row beside the terminal twin of the same name.
    const listFacets = (view) => {
      const items = view.queueItems ?? [];
      const waitingRow = items.find((item) => item.label === PLAN_ADDRESS);
      const twinRow = items.find((item) => item.label === `${TWIN_NAMESPACE}/${PLAN_NAME}`);
      return [
        [
          `the opened tab is ${TARGET}\u2019s`,
          (view.selectedTabs ?? []).includes(TARGET),
          JSON.stringify(view.selectedTabs),
        ],
        [
          `the panel's page title is ${APPROVALS_TITLE_TEXT}`,
          (view.titles ?? []).includes(APPROVALS_TITLE_TEXT),
          JSON.stringify(view.titles),
        ],
        [
          'the section nav marks Approvals current',
          (view.navCurrent ?? []).includes(APPROVALS_TITLE_TEXT),
          JSON.stringify(view.navCurrent),
        ],
        [
          'the real all-phase list shows the waiting plan\u2019s row (namespace/name/scope/classification/phase)',
          waitingRow !== undefined &&
            [PLAN_NAMESPACE, PLAN_NAME, 'application', 'destructive', 'pending-approval'].every(
              (word) => waitingRow.text.includes(word),
            ),
          JSON.stringify(items),
        ],
        [
          `the list shows the terminal twin\u2019s row beside the SAME name (${TWIN_NAMESPACE}, completed)`,
          twinRow !== undefined &&
            [TWIN_NAMESPACE, PLAN_NAME, 'completed'].every((word) => twinRow.text.includes(word)) &&
            items.filter((item) => item.text.includes(PLAN_NAME)).length >= 2,
          JSON.stringify(items),
        ],
      ];
    };
    await waitFor(
      async () => {
        const view = await visiblePanelView(app);
        results.listLanding = view;
        const rows = listFacets(view);
        if (!rows.every(([, ok]) => ok)) return false; // keep waiting
        for (const [name, ok, detail] of rows) say(name, ok, detail);
        return true;
      },
      OPEN_BOUND,
      `the ${TARGET} tab at the real Approvals list after the row\u2019s own open`,
    ).catch(() => {
      const view = results.listLanding ?? {};
      for (const [name] of listFacets(view)) say(name, false, 'the list never landed');
    });
    await app.captureTo(path.join(evidence, 'approvals-list.png'));

    // The list's ONE affordance: the exact-address name button of the
    // WAITING plan (its accessible name is the row's whole address), clicked
    // on the page's own event path.
    const openClick = await clickVisible(
      app,
      `const visible = (el) => !!(el && el.offsetParent !== null);
const row = [...document.querySelectorAll('button[aria-label="${PLAN_ADDRESS}"]')]
  .filter(visible)[0];
if (!row) return 'missing';
if (row.disabled) return 'disabled';
row.click();
return 'clicked';`,
    );
    say(
      `the waiting row's exact-address button was clicked (${PLAN_ADDRESS})`,
      openClick === 'clicked',
      openClick,
    );
    if (openClick !== 'clicked')
      throw new Error(`the exact-address button did not click: ${openClick}`);

    // The real card: every fact the fixture's plan carries, observed on the
    // page — and the exactness facts (the twin's namespace never appears).
    const cardFacets = (view) => {
      const h2s = view.h2s ?? [];
      const callouts = view.calloutTitles ?? [];
      const codes = view.codes ?? [];
      const cells = view.cells ?? [];
      const notes = view.notes ?? [];
      const quotes = view.quotes ?? [];
      const buttons = view.buttons ?? [];
      const detail = view.detailText ?? '';
      return [
        [
          `the card's title is the exact plan address ${PLAN_ADDRESS}`,
          view.detailTitle === PLAN_ADDRESS,
          JSON.stringify({ detailTitle: view.detailTitle, titles: view.titles }),
        ],
        [
          `the card kept ${TARGET}\u2019s tab and the Approvals nav`,
          (view.selectedTabs ?? []).includes(TARGET) &&
            (view.navCurrent ?? []).includes(APPROVALS_TITLE_TEXT),
          JSON.stringify({ tabs: view.selectedTabs, nav: view.navCurrent }),
        ],
        [
          `the identity is the addressed plan (phase words "${NO_PHASE_WORDS}", created timestamp in display or title)`,
          detail.includes(PLAN_ADDRESS) &&
            (detail.includes(FIXTURE_TIME_MARK) ||
              (view.detailTitles ?? []).some((t) => t.includes(FIXTURE_TIME_MARK))) &&
            detail.includes(NO_PHASE_WORDS),
          JSON.stringify(detail.slice(0, 200)),
        ],
        [
          `the card nowhere shows the twin's namespace ${TWIN_NAMESPACE} (exact, no lookalike)`,
          !detail.includes(TWIN_NAMESPACE),
          `twin namespace shown in detail pane: ${detail.includes(TWIN_NAMESPACE)}`,
        ],
        [
          'the scope facts are the plan\u2019s own (application, production environment)',
          h2s.includes('Scope') &&
            codes.includes('application') &&
            codes.includes('production') &&
            codes.includes(PLAN_NAME),
          JSON.stringify(codes),
        ],
        [
          `the reject heading is the app-scope refusal: ${REJECT_HEADING}`,
          callouts.includes(REJECT_HEADING),
          JSON.stringify({ callouts, h2s }),
        ],
        [
          'the webhook rule is quoted verbatim as guidance (nothing was sent)',
          quotes.length === 1 && quotes[0] === APPLICATION_REJECT_RULE,
          JSON.stringify(quotes),
        ],
        [
          'the trigger names its change and carries the available approval-content hash',
          [
            'application-source-change',
            'application.spec.source.targetRevision',
            'main',
            'release/2',
            APPROVED_SPEC_HASH,
          ].every((word) => codes.includes(word)) &&
            detail.includes('the approval content hash this plan was cut for'),
          JSON.stringify(codes),
        ],
        [
          'the changes table shows both recorded entries (an explicit null half, an omitted pair)',
          h2s.includes('Changes') &&
            detail.includes('2 entries, in controller order') &&
            CHANGE_CELL_WORDS.every((word) => cells.includes(word)) &&
            codes.every((code) => code !== 'undefined'),
          JSON.stringify(cells),
        ],
        [
          'the risk facts are the plan\u2019s own (no/yes, 5m, 12GiB, the roll-up pills)',
          codes.includes('no') &&
            codes.includes('yes') &&
            codes.includes('5m') &&
            codes.includes('12GiB') &&
            detail.includes('schema-changing'),
          JSON.stringify(codes),
        ],
        [
          'the plan steps are the recorded order with reversibility',
          detail.includes('Back up the orders database') &&
            detail.includes('Drop orders.legacy_note') &&
            detail.includes('· reversible') &&
            detail.includes('· not reversible'),
          JSON.stringify(detail.slice(0, 400)),
        ],
        [
          'the page offers Approve… without Reject… (pending application scope) and honest app-scope no-reject note',
          notes.some((note) =>
            note.includes('application-scope plan cannot be rejected anywhere'),
          ) &&
            buttons.includes('Approve…') &&
            !buttons.some((label) => /reject/i.test(label)),
          JSON.stringify({ notes, buttons }),
        ],
      ];
    };
    await waitFor(
      async () => {
        const view = await visiblePanelView(app);
        results.planCard = view;
        const rows = cardFacets(view);
        if (!rows.every(([, ok]) => ok)) return false; // keep waiting
        for (const [name, ok, detail] of rows) say(name, ok, detail);
        return true;
      },
      DETAIL_BOUND,
      `the exact plan card (${PLAN_ADDRESS}) after the list button`,
    ).catch(() => {
      const view = results.planCard ?? {};
      for (const [name] of cardFacets(view)) say(name, false, 'the card never landed');
    });
    timing.rowOpenedAt = Date.now();
    await app.captureTo(path.join(evidence, 'plan-detail.png'));

    // The wire side of the exactness: the app asked the owned cluster for the
    // EXACT plan address and nothing looser — no twin fetch, no name-only
    // search route exists to fall back to.
    const planRoutes = fixture.routes.filter((route) => route.path.includes('/migrationplans'));
    const pointRoutes = fixture.routes.filter((route) => route.path === PLAN_POINT_PATH);
    say(
      `the plan page's read went to the EXACT address ${PLAN_POINT_PATH}`,
      pointRoutes.length >= 1 && pointRoutes.every((r) => r.method === 'GET' && r.status === 200),
      JSON.stringify(pointRoutes),
    );
    say(
      `the twin's address was never fetched (${TWIN_POINT_PATH})`,
      fixture.routes.every((route) => route.path !== TWIN_POINT_PATH),
      JSON.stringify(planRoutes),
    );
    say(
      'the plan reads asked for no address beyond the collection list and the exact plan',
      planRoutes.every((route) => [PLAN_COLLECTION_PATH, PLAN_POINT_PATH].includes(route.path)),
      JSON.stringify(planRoutes),
    );

    // STAGE 7 — one later unchanged cycle: the pending list re-read through
    // this same app must stay deduped — still one Notify, still one entry.
    const readsBeforeNoop = fixture.migrationPlanReads.length;
    await waitFor(
      () =>
        fixture.migrationPlanReads.length >= readsBeforeNoop + 1 &&
        fixture.migrationPlanReads[fixture.migrationPlanReads.length - 1].state === 'pending',
      NOOP_BOUND,
      'the later unchanged pending read through the real app',
    );
    say(
      'the later cycle read the unchanged pending list',
      true,
      JSON.stringify(fixture.migrationPlanReads.slice(-2)),
    );
    say(
      'the whole session delivered EXACTLY ONE total Notify (deduped across lock, click and unlock)',
      notifies().length === 1,
      `${notifies().length} notifies`,
    );
    say(
      'nothing closed the notice through the whole session',
      closes().length === 0,
      `${closes().length} closes`,
    );
    snapshotRawStore(fixture.dataRoot, path.join(evidence, 'inbox-store-final.json'));
    const finalStore = decodeStore(fixture.dataRoot);
    const finalApprovals = finalStore?.entries.filter((entry) => entry.kind === 'approval') ?? [];
    say(
      'the durable Inbox still holds EXACTLY ONE approval for this target',
      finalApprovals.length === 1 && finalApprovals[0]?.eventTarget === TARGET,
      `${finalApprovals.length} approval entries`,
    );

    // WI-1188's zero-write evidence, over the WHOLE session (lock, click,
    // unlock, drill-in included): every request the app made to the owned
    // cluster was a GET. Approve/reject would need a write somewhere; the
    // card's guidance stayed guidance and the walk never wrote anything.
    say(
      'the whole session wrote nothing: every cluster request was a GET',
      fixture.routes.length >= 1 && fixture.routes.every((route) => route.method === 'GET'),
      `${fixture.routes.length} routes, methods ${JSON.stringify([
        ...new Set(fixture.routes.map((route) => route.method)),
      ])}`,
    );

    results.helperErrors = helperErrors.join('');
    const ok = assertions.every((a) => a.ok);
    exitCode = ok ? 0 : 1;
    results.attempts.at(-1).result = ok ? 'passed' : 'assertions-failed';
  } catch (cause) {
    const entry = results.attempts.at(-1);
    if (entry && entry.result === undefined) entry.error = cause.message;
    console.error(cause.stack ?? String(cause));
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
