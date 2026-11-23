// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// WI-989 — the complete native approval journey on an isolated Linux desktop
// fixture, in ONE real test-build WebView session:
//
//   owned Xvfb + owned private D-Bus  (approval-bus/session.mjs's group: the
//     accepted xvfb-run -a → dbus-run-session → tauri-driver shape, plus the
//     one inner step that records the private bus's address into an owned file)
//   owned loopback cluster            (fixture.mjs: the WI-840 fake Kubernetes
//     API + WI-845/WI-989 controlled phases, REAL pinned kubectl reads only)
//   owned notification service        (approval-bus/wi989-bus notify-recorder:
//     owns org.freedesktop.Notifications on THAT bus alone, records every
//     Notify verbatim, and turns a `click <id>` line into the REAL
//     ActionInvoked signal — a user's click, never a mock NAVIGATE event)
//   owned KSNI watcher                (approval-bus/wi989-bus tray-watcher:
//     owns org.kde.StatusNotifierWatcher on THAT bus, records the real
//     StatusNotifierItem registration and its real production properties)
//
// The walk: unlock the app with its fake test-build auth; the app's own
// notifier reads the MigrationPlanList EMPTY (the known-empty baseline —
// readback via the fixture's ledger, quiet on the recorder, no approvals in
// the durable Inbox store); the fixture flips IN MEMORY to one pending plan;
// the app's next real cycle reads it — the plan appears durably in the
// Inbox (store bytes + the actual WebView's Inbox), the owned recorder
// receives EXACTLY ONE generic Notify with the B100 words for that target,
// the click file becomes one real ActionInvoked, and the app's own
// reveal-first commit opens THAT target's Approvals section in the actual
// WebView ( asserted on the DOM: the selected tab, the section's page title,
// the planned-section words naming this target). The tray's KSNI output is
// recorded throughout. No host display, no host session bus, no ambient
// credentials, no network beyond the owned loopback listener.
//
// Usage (from desktop/, in the nix devshell):
//   bun e2e/native/approval-journey.mjs --application <abs built binary>
//        [--bus-helper <abs wi989-bus>]
// Exits 0 passed · 1 assertion/scenario failure · 2 usage · 3 startup/cleanup failure.

import { spawn } from 'node:child_process';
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
import { decodeStore, snapshotRawStore } from './inbox-proof.mjs';
import { onPath } from './native-session.mjs';

const HERE = import.meta.dirname;
const BASE = path.join(HERE, '.artifacts'); // the only owned fixture base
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
const APPROVALS_PLANNED_TEXT = 'Approvals arrive in D.7.';
const NOTICE_TITLE = 'Approval needed';
const NOTICE_BODY = `${TARGET}: 1 change waits for your approval`;
const ADDRESS_BOUND = 15_000;
const HELPER_BOUND = 10_000;
const COLD_START_BOUND = 90_000; // the first WebKitGTK paint under a fresh Xvfb
const TRAY_BOUND = 60_000; // the watcher polls the menu every 5 s
const NOOP_BOUND = 240_000; // the next cycle: the 60 s spacing + the read
// The tray status line's own words (tray/model.rs's running_line and
// STARTING): the dbusmenu header carries them verbatim, and they are the
// 0→1 oracle's discriminating facts — a "?" (starting unknown) can never
// match either.
const NO_PENDING_WORDS = 'no pending approvals';
const ONE_PENDING_WORDS = '1 approval pending';

/** The wire words of one menu-layout evidence line (its Debug text), or '' . */
function trayWords(line) {
  const value = line?.value;
  const text = typeof value === 'string' ? value : value?.text;
  return typeof text === 'string' ? text : '';
}
const BASELINE_BOUND = 150_000; // the app's first cycle: startup + one kubectl read
const PENDING_BOUND = 200_000; // the second cycle: the 60 s spacing + the read
const NOTIFY_BOUND = 30_000;
const CLICK_BOUND = 10_000;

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
        `usage: bun e2e/native/approval-journey.mjs --application <absolute built binary> [--bus-helper <absolute wi989-bus>] (${name} missing)`,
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

function readJsonl(file) {
  try {
    return fs
      .readFileSync(file, 'utf8')
      .split('\n')
      .filter((line) => line.trim() !== '')
      .flatMap((line) => {
        try {
          return [JSON.parse(line)];
        } catch {
          return [];
        }
      });
  } catch {
    return [];
  }
}

async function main() {
  const args = parseArgs(process.argv.slice(2));
  if (args === null) process.exit(2);
  const missing = TOOLS.filter((name) => !onPath(name));
  if (missing.length > 0)
    process.exit(console.error(`missing devshell tooling on PATH: ${missing.join(', ')}`) || 3);

  fs.mkdirSync(BASE, { recursive: true });
  fs.chmodSync(BASE, 0o700);
  const evidence = fs.mkdtempSync(path.join(BASE, 'journey-'));
  fs.chmodSync(evidence, 0o700);
  // The bus socket's home sits on a SHORT owned scratch path: unix sockets
  // cannot carry this worktree's long .artifacts paths ("Socket name too
  // long", probe-verified). The socket's dir is created 0700 here and removed
  // at cleanup; every durable evidence file lives under the owned .artifacts
  // root above.
  fs.mkdirSync('/tmp/opencode', { recursive: true });
  const busDir = fs.mkdtempSync('/tmp/opencode/wi989-bus-');
  fs.chmodSync(busDir, 0o700);
  // The journey-owned XDG_RUNTIME_DIR: the app's runtime chain (its session
  // runtime dir, the single-instance socket) lives HERE, never under the
  // ambient /run/user/<uid>.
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
    scope: 'WI-989 native approval journey: one real test-build window on owned Xvfb + private bus',
    application: args.application,
    busHelper: args.busHelper,
    evidenceDir: evidence,
    busDir,
    attempts: [],
    assertions,
    exits,
  };
  const resultPath = path.join(evidence, 'results.json');
  let exitCode = 1;
  let fixture = null;
  let group = null;
  let app = null;
  let recorder = null;
  let watcher = null;
  try {
    // The loopback cluster: empty plans first — the known-empty baseline —
    // and the held application phase (WI-845's accepted default).
    fixture = await createFixture({ applicationState: 'held', migrationPlanState: 'empty' });
    const storeRoot = { root: fixture.root, store: fixture.storeRoot, data: fixture.dataRoot };

    // The driver group: owned display + the journey's OWN private bus (the
    // WI-980 owned contract, socket inside the owned bus dir) + the address file.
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

    // The owned notification recorder and the owned KSNI watcher, on THAT
    // bus and nowhere else (the helper refuses any other address shape).
    const busArgs = (role, extra) => [
      args.busHelper,
      role,
      '--address',
      address,
      '--evidence',
      path.join(evidence, role),
      '--ready',
      path.join(busDir, `${role}.ready`),
      '--stop',
      path.join(busDir, `${role}.stop`),
      ...extra,
    ];
    const helperArgv = (role, extra) => busArgs(role, extra);
    const recorderArgv = helperArgv('notify-recorder', ['--click', path.join(busDir, 'click')]);
    const watcherArgv = helperArgv('tray-watcher', []);
    recorder = spawn(recorderArgv[0], recorderArgv.slice(1), {
      stdio: ['ignore', 'ignore', 'pipe'],
    });
    watcher = spawn(watcherArgv[0], watcherArgv.slice(1), { stdio: ['ignore', 'ignore', 'pipe'] });
    const helperErrors = [];
    recorder.stderr.on('data', (chunk) => helperErrors.push(`recorder: ${chunk}`));
    watcher.stderr.on('data', (chunk) => helperErrors.push(`watcher: ${chunk}`));
    await waitFor(
      () =>
        fs.existsSync(path.join(busDir, 'notify-recorder.ready')) &&
        fs.existsSync(path.join(busDir, 'tray-watcher.ready')),
      HELPER_BOUND,
      'the owned recorder and watcher to own their bus names',
    );
    say('the owned recorder owns org.freedesktop.Notifications on the private bus', true, ':ready');
    say('the owned watcher owns org.kde.StatusNotifierWatcher on the private bus', true, ':ready');

    // The driver itself, then the app session over it.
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

    // Unlock: the smoke's accepted Enter path, now that the fixture env
    // reaches the app (with APPRAFTER_DESKTOP_TEST_PASSWORD the fake reports
    // passwordField=true — the lock screen is the password form; without the
    // env it degrades to the button-only shape, probe-verified). The FIRST
    // element find carries the cold-start bound: a first WebKitGTK paint
    // under a fresh Xvfb has no caches yet.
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

    // STAGE 1 — the baseline: the app's own notifier reads the plans EMPTY.
    await waitFor(
      () => fixture.migrationPlanReads.length >= 1,
      BASELINE_BOUND,
      'the first MigrationPlanList read through the real app',
    );
    // A settle window so the cycle's OWN commit is done before the quiet verdict.
    await new Promise((resolve) => setTimeout(resolve, 5_000));
    const baselineReads = fixture.migrationPlanReads.slice();
    say(
      'the baseline MigrationPlanList read was served EMPTY',
      baselineReads.length >= 1 && baselineReads[baselineReads.length - 1].state === 'empty',
      JSON.stringify(baselineReads),
    );
    const baselineNotifies = readJsonl(
      path.join(evidence, 'notify-recorder', 'notify-recorder.jsonl'),
    ).filter((line) => line.kind === 'notify');
    say(
      'the baseline is quiet: the owned recorder received no Notify',
      baselineNotifies.length === 0,
      `${baselineNotifies.length} notifies`,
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

    // The tray's SETTLED NO-APPROVAL baseline, on the wire, BEFORE the flip:
    // the dbusmenu header's own words must be the known-zero status line
    // ("no pending approvals") — never the starting unknown ("the notifier
    // has not answered yet", the "?" state). This is the 0 side of the 0→1
    // oracle; a flip before it would mistake unknown→one for zero→one.
    const trayFile = path.join(evidence, 'tray-watcher', 'tray-watcher.jsonl');
    await waitFor(
      () => readJsonl(trayFile).some((line) => trayWords(line).includes(NO_PENDING_WORDS)),
      TRAY_BOUND,
      'the tray\u2019s settled no-approval state (menu header "no pending approvals")',
    ).catch(() => {
      const observed = readJsonl(trayFile)
        .filter((line) => line.kind === 'menu-layout')
        .map((line) => trayWords(line));
      say(
        'the tray\u2019s settled no-approval state (menu header "no pending approvals")',
        false,
        `observed menu layouts: ${JSON.stringify(observed)}`,
      );
      throw new Error('the tray never reported the settled no-approval state; flip refused');
    });
    say(
      'the tray\u2019s settled no-approval state (menu header "no pending approvals")',
      true,
      'the 0 side of the 0→1 oracle is on the wire',
    );

    // STAGE 2 — the fixture flips IN MEMORY (no HTTP control route), and the
    // app's next real cycle reads one pending plan.
    const flipAt = Date.now();
    fixture.setMigrationPlanState('pending');
    const baselineReadCount = baselineReads.length;
    await waitFor(
      () =>
        fixture.migrationPlanReads.length >= baselineReadCount + 1 &&
        fixture.migrationPlanReads[fixture.migrationPlanReads.length - 1].state === 'pending',
      PENDING_BOUND,
      'the pending MigrationPlanList read through the real app',
    );
    const pendingReadAt = Date.now();
    say(
      'the app read the pending plan list after the in-memory flip',
      true,
      JSON.stringify(fixture.migrationPlanReads),
    );

    // EXACTLY ONE generic Notify, for this target, with the B100 words.
    await waitFor(
      () =>
        readJsonl(path.join(evidence, 'notify-recorder', 'notify-recorder.jsonl')).some(
          (line) => line.kind === 'notify',
        ),
      NOTIFY_BOUND,
      'the approval Notify on the owned bus',
    );
    const notifies = readJsonl(
      path.join(evidence, 'notify-recorder', 'notify-recorder.jsonl'),
    ).filter((line) => line.kind === 'notify');
    const closes = readJsonl(
      path.join(evidence, 'notify-recorder', 'notify-recorder.jsonl'),
    ).filter((line) => line.kind === 'close');
    say(
      'the owned recorder received EXACTLY ONE Notify',
      notifies.length === 1,
      `${notifies.length} notifies`,
    );
    say(
      'nothing closed the notice on the owned bus',
      closes.length === 0,
      `${closes.length} closes`,
    );
    const notice = notifies[0];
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

    // The durable Inbox: the real store's bytes, snapshotted, then decoded.
    const snapshot = snapshotRawStore(fixture.dataRoot, path.join(evidence, 'inbox-store.json'));
    const store = decodeStore(fixture.dataRoot);
    const approvals = store?.entries.filter((entry) => entry.kind === 'approval') ?? [];
    say(
      'the durable Inbox store holds the approval for this target',
      approvals.length >= 1 && approvals.every((entry) => entry.eventTarget === TARGET),
      `${approvals.length} approval entries; store file ${snapshot?.name ?? 'MISSING'}`,
    );
    say(
      'the approval entry is unread (a waiting decision)',
      approvals.length >= 1 && approvals.every((entry) => entry.read === false),
      JSON.stringify(approvals.map((entry) => entry.read)),
    );

    // The actual WebView's Inbox: the bell, then the approval row. The bell's
    // click rides the page's own event path like the unlock button's.
    const bell = await app.find('button[aria-label^="Notifications"]');
    await app.query('POST', '/execute/sync', {
      script: 'arguments[0].click(); return true;',
      args: [{ 'element-6066-11e4-a52e-4f735466cecf': bell }],
    });
    const row = await app.find(`.inbox-row[data-kind="approval"][data-target="${TARGET}"]`);
    const rowTitle = await app.text(row);
    say(
      `the Inbox row shows the approval for ${TARGET}`,
      rowTitle.includes(`Approval needed on ${TARGET}`),
      rowTitle,
    );
    await app.captureTo(path.join(evidence, 'inbox-view.png'));

    // STAGE 3 — the click: one REAL ActionInvoked on the owned bus (the
    // recorder plays the notification server's click), never a mock event.
    if (typeof noticeId !== 'number') throw new Error(`the notice id is not a number: ${noticeId}`);
    fs.writeFileSync(path.join(busDir, 'click'), `click ${noticeId}\n`, { mode: 0o600 });
    await waitFor(
      () =>
        readJsonl(path.join(evidence, 'notify-recorder', 'notify-recorder.jsonl')).some(
          (line) => line.kind === 'action-invoked',
        ),
      CLICK_BOUND,
      'the ActionInvoked signal on the owned bus',
    );
    const clicks = readJsonl(
      path.join(evidence, 'notify-recorder', 'notify-recorder.jsonl'),
    ).filter((line) => line.kind === 'action-invoked');
    say(
      'the owned server sent exactly one ActionInvoked for the notice',
      clicks.length === 1 && clicks[0].id === noticeId,
      JSON.stringify(clicks),
    );

    // The app's own commit: the tab for THIS target, at the Approvals
    // section. The reads go through the page's own DOM over execute, keeping
    // only VISIBLE elements (offsetParent non-null): hidden Activity views
    // keep their DOM, and WebDriver text() of a hidden element is "" — the
    // document-order element find alone answered with hidden views' text.
    await waitFor(
      async () => {
        const probe = await app.query('POST', '/execute/sync', {
          script: `const visible = (el) => !!(el && el.offsetParent !== null);
const texts = (sel) => [...document.querySelectorAll(sel)].filter(visible).map((e) => e.textContent.trim());
const tabs = [...document.querySelectorAll('button[role="tab"][aria-selected="true"]')]
  .filter(visible)
  .map((b) => b.getAttribute('aria-label'));
return JSON.stringify({
  selectedTabs: tabs,
  titles: texts('[id^="tabpanel-"] h1.page-title'),
  states: texts('[id^="tabpanel-"] h2.state-title'),
  hints: texts('[id^="tabpanel-"] code'),
  navCurrent: texts('button[aria-current="page"]'),
});`,
          args: [],
        });
        const view = JSON.parse(probe ?? '{}');
        results.navigation = view;
        const tabOk =
          Array.isArray(view.selectedTabs) &&
          view.selectedTabs.length === 1 &&
          view.selectedTabs[0] === TARGET;
        const titleOk = (view.titles ?? []).includes(APPROVALS_TITLE_TEXT);
        const stateOk = (view.states ?? []).includes(APPROVALS_PLANNED_TEXT);
        const hintOk = (view.hints ?? []).some((hint) =>
          hint.includes(`apprafter target use ${TARGET}`),
        );
        const navOk = (view.navCurrent ?? []).includes(APPROVALS_TITLE_TEXT);
        if (!(tabOk && titleOk && stateOk && hintOk)) return false; // keep waiting
        say(
          `the selected tab is ${TARGET}\u2019s and only tab`,
          tabOk,
          JSON.stringify(view.selectedTabs),
        );
        say(
          `the panel's page title is ${APPROVALS_TITLE_TEXT}`,
          titleOk,
          JSON.stringify(view.titles),
        );
        say(
          `the approvals section's own words name the planned screen: ${APPROVALS_PLANNED_TEXT}`,
          stateOk,
          JSON.stringify(view.states),
        );
        say(
          `the section hint points at this target: apprafter target use ${TARGET}`,
          hintOk,
          JSON.stringify(view.hints),
        );
        say('the section nav marks Approvals current', navOk, JSON.stringify(view.navCurrent));
        return true;
      },
      CLICK_BOUND,
      `the ${TARGET} tab at the Approvals section after the click`,
    ).catch(() => {
      const view = results.navigation ?? {};
      say(
        `the selected tab is ${TARGET}\u2019s and only tab`,
        false,
        JSON.stringify(view.selectedTabs),
      );
      say(`the panel's page title is ${APPROVALS_TITLE_TEXT}`, false, JSON.stringify(view.titles));
      say(
        `the approvals section's own words name the planned screen: ${APPROVALS_PLANNED_TEXT}`,
        false,
        JSON.stringify(view.states),
      );
      say(
        `the section hint points at this target: apprafter target use ${TARGET}`,
        false,
        JSON.stringify(view.hints),
      );
      say('the section nav marks Approvals current', false, JSON.stringify(view.navCurrent));
    });
    await app.captureTo(path.join(evidence, 'approvals-section.png'));
    results.appPidAliveBeforeClose = app.appAlive();

    // STAGE 4 — the no-op re-read: a LATER cycle reads the UNCHANGED pending
    // list through this same real app. It must change nothing: still exactly
    // one durable approval, still exactly one total Notify.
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
      JSON.stringify(fixture.migrationPlanReads),
    );
    const noopNotifies = readJsonl(
      path.join(evidence, 'notify-recorder', 'notify-recorder.jsonl'),
    ).filter((line) => line.kind === 'notify');
    const noopCloses = readJsonl(
      path.join(evidence, 'notify-recorder', 'notify-recorder.jsonl'),
    ).filter((line) => line.kind === 'close');
    say(
      'the no-op re-read delivered nothing: still EXACTLY ONE total Notify',
      noopNotifies.length === 1,
      `${noopNotifies.length} notifies`,
    );
    say(
      'nothing closed the notice through the whole session',
      noopCloses.length === 0,
      `${noopCloses.length} closes`,
    );
    const noopStore = decodeStore(fixture.dataRoot);
    const noopApprovals = noopStore?.entries.filter((entry) => entry.kind === 'approval') ?? [];
    say(
      'the durable Inbox still holds EXACTLY ONE approval after the re-read',
      noopApprovals.length === 1 && noopApprovals[0]?.eventTarget === TARGET,
      `${noopApprovals.length} approval entries`,
    );
    snapshotRawStore(fixture.dataRoot, path.join(evidence, 'inbox-store-after-reread.json'));

    // The tray oracle on that same bus: the 0→1 facts, from the production
    // KSNI output the owned watcher recorded.
    const trayLines = readJsonl(trayFile);
    const registrations = trayLines.filter((line) => line.kind === 'register');
    const itemProps = trayLines.filter((line) => line.kind === 'item-prop');
    const changes = trayLines.filter((line) => line.kind === 'item-changed');
    const menus = trayLines.filter((line) => line.kind === 'menu-layout');
    results.tray = {
      registrations,
      itemPropCount: itemProps.length,
      changes,
      menuLayouts: menus.map((line) => ({ at: line.at, words: trayWords(line) })),
    };
    say(
      'the tray registered one StatusNotifierItem on the private bus',
      registrations.length === 1,
      JSON.stringify(registrations),
    );
    const readable = itemProps.filter((line) => line.value?.ok === true);
    say(
      'the watcher read the item\u2019s real KSNI properties',
      readable.length >= 3,
      `${readable.length} properties ok: ${JSON.stringify(readable.map((line) => line.prop))}`,
    );
    // (a) The SETTLED ZERO: the menu header carried the known-zero words —
    // observed before the flip (see the gate above); this re-check ties the
    // recorded line to the oracle.
    const zeroLayouts = menus.filter((line) => trayWords(line).includes(NO_PENDING_WORDS));
    say(
      'the tray showed the known-zero status line ("no pending approvals")',
      zeroLayouts.length >= 1,
      JSON.stringify(zeroLayouts.map((line) => ({ at: line.at, words: trayWords(line) }))),
    );
    // (b) The COUNT ONE: after the flip's read, the header's words moved to
    // the one-approval status line — the 1 side of the oracle, words that
    // cannot be a "?" or a zero.
    const oneLayouts = menus.filter(
      (line) =>
        trayWords(line).includes(ONE_PENDING_WORDS) &&
        typeof line.at === 'number' &&
        line.at >= pendingReadAt - 2_000,
    );
    say(
      'the tray showed the count-one status line ("1 approval pending") after the flip',
      oneLayouts.length >= 1,
      JSON.stringify(menus.map((line) => ({ at: line.at, words: trayWords(line) }))),
    );
    // Ordering: zero observed before one — never unknown straight to one.
    const ordered =
      zeroLayouts.length >= 1 &&
      oneLayouts.length >= 1 &&
      Math.max(...zeroLayouts.map((line) => line.at ?? 0)) <=
        Math.min(...oneLayouts.map((line) => line.at ?? Number.MAX_SAFE_INTEGER));
    say(
      'the tray\u2019s zero state was observed BEFORE its count-one state',
      ordered,
      `zero at ${zeroLayouts.map((line) => line.at)}, one at ${oneLayouts.map((line) => line.at)}`,
    );
    // (c) The icon: the pixmap the item served before the flip vs after — a
    // rendered badge is the visual half of the same 0→1 fact. item-prop
    // lines carry {ok,text}; item-changed lines carry the text directly.
    const pixmapOf = (line) => (typeof line?.value === 'string' ? line.value : line?.value?.text);
    const pixmapLines = [...itemProps, ...changes].filter(
      (line) =>
        line.prop === 'IconPixmap' &&
        (line.value?.ok === true || typeof line.value === 'string') &&
        typeof line.at === 'number',
    );
    const preFlipPixmaps = pixmapLines.filter((line) => line.at <= flipAt);
    const preFlipPixmap = preFlipPixmaps.at(-1)?.value?.text ?? preFlipPixmaps.at(-1)?.value;
    const postFlipPixmap = pixmapLines.filter(
      (line) =>
        line.at > flipAt &&
        line.kind === 'item-changed' &&
        preFlipPixmap !== undefined &&
        pixmapOf(line) !== preFlipPixmap,
    );
    say(
      'the item\u2019s IconPixmap changed after the flip (the badge render)',
      postFlipPixmap.length >= 1,
      preFlipPixmap === undefined
        ? 'no pixmap was read before the flip'
        : `${postFlipPixmap.length} changed pixmap reads after the flip (pre-flip bytes: ${String(preFlipPixmap).slice(0, 80)}…)`,
    );
    // (d) The tray STAYS at one through the no-op re-read: the LAST menu
    // layout still says one, and no zero line reappeared after the flip.
    const lastMenu = menus.at(-1);
    say(
      'the tray still shows the count-one status line after the no-op re-read',
      lastMenu !== undefined && trayWords(lastMenu).includes(ONE_PENDING_WORDS),
      lastMenu === undefined ? 'no menu layouts recorded' : trayWords(lastMenu),
    );
    const backToZero = menus.filter(
      (line) =>
        trayWords(line).includes(NO_PENDING_WORDS) &&
        !trayWords(line).includes(ONE_PENDING_WORDS) &&
        typeof line.at === 'number' &&
        line.at > flipAt,
    );
    say(
      'the tray never fell back to the zero status line after the flip',
      backToZero.length === 0,
      `${backToZero.length} post-flip zero layouts`,
    );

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
    // Cleanup, measured: helper stop files → helper exits → group stop →
    // app pid gone → fixture root gone → bus dir gone.
    try {
      if (app) {
        const { sessionDeleted } = await app.close();
        exits.appSessionDelete = sessionDeleted === true;
      }
    } catch (cause) {
      exits.appSessionDelete = `error: ${cause.message}`;
    }
    for (const [name, child, stopFile] of [
      ['recorder', recorder, path.join(busDir, 'notify-recorder.stop')],
      ['watcher', watcher, path.join(busDir, 'tray-watcher.stop')],
    ]) {
      if (!child) continue;
      exits[`${name}Stop`] = await stopBusRole(child, stopFile);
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
        exits.recorderStop === 'exit 0' &&
        exits.watcherStop === 'exit 0' &&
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

/** The helper's stop: its stop file, a bounded exit wait, then TERM, then KILL. */
async function stopBusRole(child, stopFile) {
  try {
    fs.writeFileSync(stopFile, 'stop\n', { mode: 0o600 });
  } catch {
    /* the stop file may already be gone with the bus dir */
  }
  const exited = await new Promise((resolve) => {
    const timer = setTimeout(() => resolve('timeout'), 3_000);
    child.once('exit', (code) => {
      clearTimeout(timer);
      resolve(`exit ${code}`);
    });
  });
  if (exited !== 'timeout') return exited;
  const term = await new Promise((resolve) => {
    const timer = setTimeout(() => resolve('timeout'), 2_000);
    child.once('exit', (code) => {
      clearTimeout(timer);
      resolve(`exit after TERM ${code}`);
    });
    child.kill('SIGTERM');
  });
  if (term !== 'timeout') return term;
  child.kill('SIGKILL');
  return 'SIGKILL';
}

await main();
