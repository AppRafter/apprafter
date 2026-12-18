// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// WI-846 native acceptance: the app-written healthy baseline, the ONE controlled Degraded
// event after the in-memory healthy→held fixture switch, the UI mark-read, and the SAME entry
// still read after a real process restart (confirmed PID1 exit, distinct PID2, a NEW actual
// held check on the same roots). ONE fixture, exactly TWO intended native sessions — no
// retries, no alternative probes; the first concrete failure stops the run with the stage
// error, recorded assertions, attempt records and literal cleanup failures preserved in
// results.json. Exits 0 passed · 1 assertion/scenario failure · 2 usage · 3 startup/cleanup.
// Rides the accepted helpers (native-session.mjs, smoke-process.waitFor, fixture.mjs) and
// the strict read-only decoder (inbox-proof.mjs); no app-data writes; PID proof stays in
// this namespace (kill(pid,0) via the session helper) — never ps.
// Usage (from desktop/, in the nix devshell):
//   bun e2e/native/inbox-restart.mjs --application <absolute built binary>
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { createFixture, TARGET } from './fixture.mjs';
import { checkPrivate, decodeStore, snapshotFile, snapshotRawStore } from './inbox-proof.mjs';
import { onPath, startNativeSession } from './native-session.mjs';
import { waitFor } from './smoke-process.mjs';

const ARTIFACTS = path.join(path.dirname(fileURLToPath(import.meta.url)), '.artifacts');
const PASSWORD = 'apprafter-native-inbox-restart-password'; // synthetic; never logged
const TOOLS = ['xvfb-run', 'dbus-run-session', 'tauri-driver', 'WebKitWebDriver', 'kubectl'];
const LOCK_FIELD = 'form.lock-password-row input';
const LOCK_SCREEN = 'main.lock-screen';
const TARGETS_TITLE = 'h1.page-title';
const TARGETS_TITLE_TEXT = 'Open a cluster';
const BELL = 'button.icon-btn[aria-label^="Notifications"]';
const PANEL = 'section.inbox-panel';
const ROWS = `${PANEL} div.inbox-row`;
const HELD_TITLE = 'shop/shop-1 reports a problem on native-fixture'; // notifier/words.rs degraded
const MODE = 'xvfb+private-dbus+owned-wrapper';
const BOUND_MS = 120_000; // every baseline/event/restart wait bound
const CADENCE_MS = 60_000; // notifier default cadence; a gap needs STRICTLY more than 3x
const W3C = 'element-6066-11e4-a52e-4f735466cecf';

function parseArgs(argv) {
  let application = null;
  for (let i = 0; i < argv.length; i += 1) {
    if (argv[i] === '--application') [application, i] = [argv[i + 1] ?? null, i + 1];
    else if (argv[i].startsWith('--application=')) application = argv[i].slice(15);
    else return console.error(`unknown argument: ${argv[i]}`) || null;
  }
  try {
    if (!application || !path.isAbsolute(application)) {
      throw new Error('usage: bun e2e/native/inbox-restart.mjs --application <absolute binary>');
    }
    if (!fs.statSync(application).isFile()) throw new Error('not a regular file');
    fs.accessSync(application, fs.constants.X_OK);
  } catch (cause) {
    return console.error(`bad --application: ${cause.message}`) || null;
  }
  return application;
}

const attr = (s, id, name) => s.query('GET', `/element/${id}/attribute/${name}`);
const prop = (s, id, name) => s.query('GET', `/element/${id}/property/${name}`);
// WebDriver's displayed check (WebKitWebDriver's legacy endpoint): attributes/textContent on
// a hidden Activity are NOT visible-UI evidence — every activated/read control needs it.
const displayed = (s, id) => s.query('GET', `/element/${id}/displayed`);
const ENTER = '\uE007'; // W3C element send-keys: focuses the control, then presses Enter
const j = JSON.stringify;

async function attrAbsent(s, id, name) {
  // A React `attr || undefined` attribute is ABSENT while unread; null or refusal = "not there".
  try {
    return (await attr(s, id, name)) == null;
  } catch (cause) {
    if (cause.name === 'no such attribute') return true;
    throw cause;
  }
}

async function findAll(s, selector) {
  const elements = await s.query('POST', '/elements', { using: 'css selector', value: selector });
  return elements.map((el) => {
    const id = el?.[W3C] ?? el?.ELEMENT;
    if (id === undefined) throw new Error(`no element id in ${j(el)}`);
    return id;
  });
}

// Bounded WebDriver bell wait: reads the real aria-label until it says exactly `want`.
const waitBell = (s, want) =>
  waitFor(
    async () => {
      const label = await attr(s, await s.find(BELL, 5_000), 'aria-label');
      if (label !== want) throw new Error(`bell label is ${j(label)}`);
      return label;
    },
    BOUND_MS,
    `bell ${want}`,
  );

// Bounded durable wait over the app-written store: a MISSING file is the retryable "not yet",
// a structural refusal inside inbox-proof throws fatal=true and escapes waitFor at once.
function storeWait(dataRoot, predicate, what) {
  return waitFor(
    async () => {
      const snap = decodeStore(dataRoot);
      return snap !== null && predicate(snap) ? snap : false;
    },
    BOUND_MS,
    what,
  );
}

const obsOf = (snap) => snap.observations.filter((o) => o.target === TARGET);
const heldReads = (fixture) => fixture.applicationReads.filter((r) => r.state === 'held').length;
const unexpected = (fixture) => fixture.routes.filter((r) => r.status !== 200);

class Stop extends Error {
  constructor(message) {
    super(message);
    this.name = 'Stop'; // recorded in stageError like every other failure class
  }
}

async function main() {
  const application = parseArgs(process.argv.slice(2));
  if (application === null) process.exit(2);
  const missing = TOOLS.filter((name) => !onPath(name));
  if (missing.length > 0)
    process.exit(console.error(`missing devshell tooling on PATH: ${missing.join(', ')}`) || 3);
  const assertions = [];
  const say = (name, ok, detail) => {
    const text = detail === undefined ? null : String(detail);
    assertions.push({ name, ok, detail: text });
    console.log(`${ok ? 'PASS' : 'FAIL'}  ${name}${text ? ` — ${text}` : ''}`);
  };
  const must = (name, ok, detail) => {
    say(name, ok, detail);
    if (!ok) throw new Stop(name);
  };
  // A timed-out wait is a FAILED assertion (exit 1), never a startup error (exit 3).
  const mustReach = async (name, attempt) => {
    try {
      await attempt;
      must(name, true, 'reached');
    } catch (cause) {
      must(name, false, cause.message);
    }
  };
  const mustBell = async (s, want, name) => {
    let label = null;
    try {
      label = await waitBell(s, want);
    } catch (cause) {
      return must(name, false, cause.message); // the timeout is the failed assertion
    }
    must(name, label === want, label);
  };
  // Genuine unlock: the password rides the field's value endpoint, the submit is the form's
  // own Enter path through the accepted helper — recorded truthfully as 'enter', no click.
  const unlockAndMount = async (s, record, n) => {
    const field = await s.find(LOCK_FIELD);
    await s.query('POST', `/element/${field}/value`, { text: PASSWORD });
    await s.enterUnlock(field);
    record.unlockAction = 'enter';
    await mustReach(`s${n}: lock gone after the Enter unlock`, s.gone(LOCK_SCREEN));
    await mustReach(
      `s${n}: Targets mounted after unlock`,
      waitFor(
        async () => {
          const text = await s.text(await s.find(TARGETS_TITLE, 5_000));
          if (text !== TARGETS_TITLE_TEXT) throw new Error(`text is ${j(text)}`);
          return text;
        },
        BOUND_MS,
        'Targets page title',
      ),
    );
  };
  // The Inbox opens through the real bell control via ENTER (the contract's sanctioned
  // keyboard activation: send-keys focuses the button, Enter activates it; recorded
  // truthfully). The synthesized element CLICK is not used: retained run evidence
  // (inbox-restart-l0gwqB, failure.png) shows a click that left the app on Targets with
  // focus unmoved — the click primitive is the one untested piece of this stack. The flip
  // is proven by the view's OWN focus effect (InboxView focuses its page title exactly
  // when shown) — the panel is already mounted (hidden) behind other views: a hidden row
  // reads attributes fine, its rendered text is "" and its buttons refuse clicks.
  const openInboxPanel = async (s, record, n) => {
    const bell = await s.find(BELL);
    must(`s${n}: bell displayed before activation`, (await displayed(s, bell)) === true);
    await s.query('POST', `/element/${bell}/value`, { text: ENTER });
    record.inboxOpenAction = 'enter';
    await mustReach(
      `s${n}: inbox view shown (its page title focused)`,
      waitFor(
        async () => {
          const active = await s.query('GET', '/element/active');
          const id = active?.[W3C] ?? active?.ELEMENT;
          return id !== undefined && (await prop(s, id, 'textContent')) === 'Notifications';
        },
        BOUND_MS,
        'inbox view shown after bell Enter',
      ),
    );
    const panel = await s.find(PANEL);
    must(`s${n}: inbox panel displayed after the focus gate`, (await displayed(s, panel)) === true);
  };
  const launch = async (n, fixture, results) => {
    // The attempt record exists BEFORE its start call: a launch failure still has its entry.
    const attempt = { session: n, mode: MODE, port: null, pid: null, error: null, result: null };
    results.attempts.push(attempt);
    const record = { unlockAction: null, inboxOpenAction: null, markReadAction: null };
    results.sessions.push(record);
    const s = await startNativeSession({
      application,
      fixture: { root: fixture.root, store: fixture.storeRoot, data: fixture.dataRoot },
      password: PASSWORD,
    });
    attempt.port = s.port;
    attempt.pid = s.pid;
    return s;
  };

  const fixture = await createFixture({ applicationState: 'healthy' });
  // The driver log path is known from the moment the fixture exists — BEFORE any launch — so
  // a startup failure (startNativeSession never returning) still leaves its log collectible.
  const driverLog = path.join(fixture.root, 'driver.log'); // startDriverGroup appends ('a')
  fs.mkdirSync(ARTIFACTS, { recursive: true });
  fs.chmodSync(ARTIFACTS, 0o700);
  // Evidence lives OUTSIDE the fixture's own root: fixture.close() removes that root, so the
  // per-session copies must sit beside it under the same owned ignored .artifacts base.
  const evidenceDir = fs.mkdtempSync(path.join(ARTIFACTS, 'inbox-restart-'));
  fs.chmodSync(evidenceDir, 0o700);
  const sessionDir = (n) => path.join(evidenceDir, `session-${n}`);
  fs.mkdirSync(sessionDir(1), { recursive: true, mode: 0o700 });
  fs.mkdirSync(sessionDir(2), { recursive: true, mode: 0o700 });
  const shot = () => path.join(fixture.root, 'screenshot.png'); // the helper's fixed filename
  const shotOf = (n) => path.join(sessionDir(n), 'screenshot.png');
  const results = {
    scope: 'native Inbox read state across a real PID restart; exactly two sessions',
    application,
    fixtureRoot: fixture.root,
    evidenceDir,
    attempts: [],
    sessions: [],
    assertions,
    requests: {},
    observations: {},
    durable: {},
    pids: {},
    gap: { appeared: false, entries: [] },
    cleanup: { session1: null, session2: null, fixture: null, evidence: null },
    failureShot: null,
    failureShotError: null,
    failureEvidenceError: null,
    stageError: null,
    overall: null,
    exit: null,
  };
  // A timed-out durable wait is recorded as its stage's failed assertion (throws Stop).
  const mustStore = async (predicate, what) =>
    storeWait(fixture.dataRoot, predicate, what).catch((cause) =>
      must(`${what} — durable wait`, false, cause.message),
    );
  let s1 = null;
  let s2 = null;
  let closed1 = false;
  let closed2 = false;
  let logOffset = 0; // session 2's driver-log slice starts after session 1's archived copy
  let exitCode = 3;
  try {
    must('fixture dataRoot starts empty', fs.readdirSync(fixture.dataRoot).length === 0);
    s1 = await launch(1, fixture, results);
    results.pids.pid1 = s1.pid;
    await unlockAndMount(s1, results.sessions[0], 1);

    // (2) App-written healthy baseline: the files lock pauses nothing (cycles run behind the
    // lock screen), so wait for the DURABLE proof — never for the unlock.
    const baseline = await mustStore((snap) => {
      const obs = obsOf(snap)[0];
      return (
        snap.entries.length === 0 && obs !== undefined && obs.epoch >= 1 && obs.checkedAt !== null
      );
    }, 'healthy baseline: empty Inbox + observation epoch>=1 checkedAt non-null');
    const baseObs = obsOf(baseline)[0];
    const okBase =
      baseline.observations.length === 1 &&
      baseline.entries.length === 0 &&
      baseObs !== undefined &&
      baseline.storeKey === baseline.file.hex;
    must('baseline frame strict', okBase, j(baseline.observations));
    const hadHealthy = fixture.applicationReads.some((r) => r.state === 'healthy');
    must('fixture served healthy application reads', hadHealthy, j(fixture.applicationReads));
    must('baseline routes all 200', unexpected(fixture).length === 0, j(unexpected(fixture)));
    results.observations.baseline = { epoch: baseObs.epoch, checkedAt: baseObs.checkedAt };
    results.durable.file = baseline.file.name;
    await mustBell(s1, 'Notifications', 'baseline bell is Notifications (known 0)');

    // (3) The controlled transition: ONLY the in-memory fake API phase flips — no HTTP
    // control route, no product write, no preseed; the next sample mints the ONE Degraded.
    fixture.setApplicationState('held');
    const heldBefore = heldReads(fixture);
    const eventSnap = await mustStore((snap) => {
      const obs = obsOf(snap)[0];
      return (
        heldReads(fixture) > heldBefore &&
        obs !== undefined &&
        obs.epoch > baseObs.epoch &&
        obs.checkedAt > baseObs.checkedAt &&
        snap.entries.length >= 1
      );
    }, 'held transition: held read + observation advance past baseline + a durable entry');
    const entry = eventSnap.entries[0];
    const id = `inbox-${entry.sequence}`;
    const eventObs = obsOf(eventSnap)[0];
    const okEvent =
      eventSnap.entries.length === 1 &&
      entry.kind === 'degraded' && // the record codec's OWN kind tag classifies the entry
      entry.eventTarget === TARGET &&
      entry.afterGap === null &&
      entry.flap === null &&
      entry.read === false &&
      eventSnap.nextSequence === entry.sequence && // the minted high-water mark (inbox.rs)
      eventObs.epoch > baseObs.epoch &&
      eventObs.checkedAt > baseObs.checkedAt;
    must('held event strict', okEvent, j(eventSnap.entries));
    results.observations.event = { epoch: eventObs.epoch, checkedAt: eventObs.checkedAt };
    await mustBell(s1, 'Notifications, 1 unread', 'bell is Notifications, 1 unread after event');

    await openInboxPanel(s1, results.sessions[0], 1);
    const rows = await findAll(s1, ROWS);
    const row = rows[0];
    const idOk = (await attr(s1, row, 'data-id')) === id;
    const kindOk = (await attr(s1, row, 'data-kind')) === 'degraded';
    const targetOk = (await attr(s1, row, 'data-target')) === TARGET;
    const rowShown = (await displayed(s1, row)) === true;
    const unreadOk =
      rows.length === 1 &&
      idOk &&
      kindOk &&
      targetOk &&
      rowShown &&
      (await attrAbsent(s1, row, 'data-read'));
    must('event row strict', unreadOk, j({ rows: rows.length, id, rowShown }));
    const rowSel = `${PANEL} div.inbox-row[data-id="${id}"]`;
    // Both visible-UI proofs of the words: the accessible name AND the RENDERED title text —
    // on the hidden Activity the rendered text answered "" (run CCPrzs); shown, it is real.
    const main = await s1.find(`${rowSel} button.inbox-row-main`);
    const aria = await attr(s1, main, 'aria-label');
    const rendered = await s1.text(await s1.find(`${rowSel} .inbox-row-title`, 5_000));
    const titleOk = aria === `Open ${HELD_TITLE}` && rendered === HELD_TITLE;
    must('row title strict', titleOk, j({ aria, rendered }));
    const toggle = await s1.find(`${rowSel} button.btn`);
    const toggleShown = (await displayed(s1, toggle)) === true;
    const toggleLabel = await s1.text(toggle);
    const readBtnOk =
      toggleShown &&
      toggleLabel === 'Mark as read' &&
      (await prop(s1, toggle, 'disabled')) === false;
    must('Mark as read shown enabled', readBtnOk, j({ toggleShown, toggleLabel }));

    // (4) Mark read through the row's own DOM control via ENTER send-keys (same recorded
    // primitive as the bell), acknowledged twice: by the UI readback (displayed control,
    // enabled 'Mark as unread', data-read) and by the durable file — no direct IPC; the
    // product's own path does all the writing.
    must('mark control displayed before activation', (await displayed(s1, toggle)) === true);
    await s1.query('POST', `/element/${toggle}/value`, { text: ENTER });
    results.sessions[0].markReadAction = 'enter';
    await mustReach(
      'mark-read UI readback (displayed, unread, enabled, data-read)',
      waitFor(
        async () => {
          const fresh = await s1.find(`${rowSel} button.btn`, 5_000);
          const shown = (await displayed(s1, fresh)) === true;
          const enabled = (await prop(s1, fresh, 'disabled')) === false;
          const read = !(await attrAbsent(s1, await s1.find(rowSel, 5_000), 'data-read'));
          const text = await s1.text(fresh);
          if (!shown || text !== 'Mark as unread' || !enabled || !read) {
            throw new Error(
              `readback not done: ${text}, shown=${shown}, enabled=${enabled}, dataRead=${read}`,
            );
          }
          return true;
        },
        BOUND_MS,
        'mark-read UI readback',
      ),
    );
    const readSnap = await mustStore((snap) => {
      const kept = snap.entries.find((e) => e.sequence === entry.sequence);
      return kept !== undefined && kept.read === true && kept.afterGap === null;
    }, 'the SAME entry persisted read=true');
    must('durable SAME entry persisted read=true', readSnap.entries.length >= 1, 'mark-read');
    await mustBell(s1, 'Notifications', 'bell back to Notifications (known 0) after mark-read');
    await s1.capture();
    fs.renameSync(shot(), shotOf(1)); // per-session evidence BEFORE the next launch overwrites
    fs.chmodSync(shotOf(1), 0o600); // the helper writes 0644; evidence must be private
    checkPrivate(shotOf(1));
    snapshotFile(readSnap.file.path, path.join(sessionDir(1), 'store-before-restart.json'));
    say('session 1 evidence captured (screenshot + store snapshot)', true, sessionDir(1));
    results.durable.entry = {
      id,
      sequence: entry.sequence,
      read: true,
      kind: entry.kind,
      event: entry.event,
    };

    // (5) Confirmed PID1 exit in THIS namespace (the helper's bounded kill(pid,0)). The
    // pre-restart REFERENCE is read only AFTER that confirmed exit — the writer is dead, so
    // PID1's last check cannot overtake it — and before launch 2; the session 1 log is
    // archived before session 2 appends to the same file.
    must('app pid 1 alive in this namespace before close', s1.appAlive() === true, j(s1.pid));
    const closed1out = await s1.close();
    closed1 = true;
    results.attempts[0].result = 'closed';
    must('pid 1 gone after close', closed1out.pidGone === true, j(closed1out.pidGone));
    results.pids.pid1Gone = true;
    snapshotFile(driverLog, path.join(sessionDir(1), 'driver.log'));
    logOffset = fs.statSync(driverLog).size;
    const refSnap = decodeStore(fixture.dataRoot);
    const refObs = refSnap === null ? undefined : obsOf(refSnap)[0];
    const refOk = refSnap !== null && refObs !== undefined;
    must('pre-restart reference readable', refOk, j(refObs ?? null));
    // The exact RAW bytes the reference was read from, archived beside the decoded evidence.
    snapshotFile(refSnap.file.path, path.join(sessionDir(1), 'store-reference-after-pid1.json'));
    const preRestart = {
      epoch: refObs.epoch,
      checkedAt: refObs.checkedAt,
      heldReads: heldReads(fixture),
      nextSequence: refSnap.nextSequence,
      afterPid1Gone: true,
    };
    results.durable.preRestartReference = preRestart;
    results.observations.preRestart = { epoch: refObs.epoch, checkedAt: refObs.checkedAt };

    // (6) Session 2 on the SAME roots: PID2 DISTINCT, a NEW held read, AND both stamps advanced.
    s2 = await launch(2, fixture, results);
    results.pids.pid2 = s2.pid;
    results.pids.distinct = s2.pid !== s1.pid;
    must('pid2 distinct and alive', s2.pid !== s1.pid && s2.appAlive() === true);
    await unlockAndMount(s2, results.sessions[1], 2);
    const postSnap = await mustStore((snap) => {
      const obs = obsOf(snap)[0];
      return (
        heldReads(fixture) > preRestart.heldReads &&
        obs !== undefined &&
        obs.epoch > preRestart.epoch &&
        obs.checkedAt > preRestart.checkedAt
      );
    }, 'post-restart actual held HTTP read AND epoch AND checkedAt advance');
    const postObs = obsOf(postSnap)[0];
    const okRestart =
      heldReads(fixture) > preRestart.heldReads &&
      postObs !== undefined &&
      postObs.epoch > preRestart.epoch &&
      postObs.checkedAt > preRestart.checkedAt;
    must('restart check strict', okRestart, j([preRestart, postSnap.observations]));
    results.observations.postRestart = { epoch: postObs.epoch, checkedAt: postObs.checkedAt };

    await openInboxPanel(s2, results.sessions[1], 2);
    await mustBell(s2, 'Notifications', 'global bell is Notifications (known 0) after restart');
    const rows2 = await findAll(s2, ROWS);
    const degraded = [];
    const gapRows = [];
    for (const r of rows2) {
      if ((await attr(s2, r, 'data-kind')) === 'degraded') degraded.push(r);
      else gapRows.push(r);
    }
    const stillRead =
      degraded.length === 1 &&
      (await attr(s2, degraded[0], 'data-id')) === id &&
      (await displayed(s2, degraded[0])) === true &&
      !(await attrAbsent(s2, degraded[0], 'data-read'));
    must('restart row strict', stillRead, j({ degraded: degraded.length, id }));
    const rendered2 = await s2.text(await s2.find(`${rowSel} .inbox-row-title`, 5_000));
    const aria2 = await attr(s2, await s2.find(`${rowSel} button.inbox-row-main`), 'aria-label');
    const wordsOk = rendered2 === HELD_TITLE && aria2 === `Open ${HELD_TITLE}`;
    must('restored words strict', wordsOk, j({ rendered: rendered2, aria: aria2 }));
    const toggle2 = await s2.find(`${rowSel} button.btn`);
    const unreadShown = (await displayed(s2, toggle2)) === true;
    const unreadLabel = await s2.text(toggle2);
    const unreadBtnOk =
      unreadShown &&
      unreadLabel === 'Mark as unread' &&
      (await prop(s2, toggle2, 'disabled')) === false;
    must('Mark as unread shown enabled', unreadBtnOk, j({ unreadShown, unreadLabel }));
    // UI rows cross-check ONE-TO-ONE against the durable entries' decoded kinds: data-kind
    // 'gap' rows ↔ kind 'gap' entries, data-kind others ↔ non-gap entries — by wire id.
    const durableGaps = postSnap.entries.filter((e) => e.kind === 'gap');
    const durableNonGap = postSnap.entries.filter((e) => e.kind !== 'gap');
    const uiGapIds = [];
    for (const r of gapRows) uiGapIds.push(await attr(s2, r, 'data-id'));
    const uiNonGapIds = [];
    for (const r of degraded) uiNonGapIds.push(await attr(s2, r, 'data-id'));
    const asSets = (ids) => j([...ids].sort());
    const gapIds = durableGaps.map((e) => `inbox-${e.sequence}`);
    const nonGapIds = durableNonGap.map((e) => `inbox-${e.sequence}`);
    const gapIdsMatch = asSets(uiGapIds) === asSets(gapIds);
    const nonGapIdsMatch = asSets(uiNonGapIds) === asSets(nonGapIds);
    must('UI gaps 1:1', gapIdsMatch, j({ ui: uiGapIds, durable: gapIds }));
    must('UI non-gaps 1:1', nonGapIdsMatch, j({ ui: uiNonGapIds, durable: nonGapIds }));
    // Every extra row must be a born-read gap row with no read toggle — never blanket-ignored.
    for (const other of gapRows) {
      const otherId = await attr(s2, other, 'data-id');
      const gapRowOk =
        (await attr(s2, other, 'data-kind')) === 'gap' &&
        !(await attrAbsent(s2, other, 'data-read')) &&
        (await findAll(s2, `${PANEL} div.inbox-row[data-id="${otherId}"] button.btn`)).length === 0;
      must(`extra row ${otherId} is a born-read gap row without a read toggle`, gapRowOk, otherId);
    }
    // A durable gap entry is allowed ONLY with every source condition satisfied, each tagged:
    // born read, afterGap null (the gap body rides the EVENT), NotRunning, from = the last
    // pre-restart check, to = the new check, the fixture target, elapsed strictly > 3x60s.
    results.gap.appeared = durableGaps.length > 0;
    for (const g of durableGaps) {
      const gid = `inbox-${g.sequence}`;
      const fact = {
        id: gid,
        kind: g.kind,
        read: g.read,
        afterGap: g.afterGap,
        target: g.eventTarget,
        from: g.gapBody === null ? null : g.gapBody.from,
        to: g.gapBody === null ? null : g.gapBody.to,
        reason: g.gapBody === null ? null : g.gapBody.reason,
        spanMs: g.gapBody === null ? null : g.gapBody.to - g.gapBody.from,
      };
      results.gap.entries.push(fact);
      const gapOk =
        g.read === true &&
        g.afterGap === null &&
        g.eventTarget === TARGET &&
        g.gapBody !== null &&
        g.gapBody.reason === 'not_running' &&
        g.gapBody.from === preRestart.checkedAt &&
        g.gapBody.to === postObs.checkedAt &&
        fact.spanMs > 3 * CADENCE_MS;
      // Every tagged condition per the reviewer's D: born read, afterGap null (the gap body
      // rides the EVENT), NotRunning, from=reference check, to=new check, target, > 3x60s.
      must(`gap ${gid} every source condition`, gapOk, j(fact));
    }
    const kept = postSnap.entries.find((e) => e.sequence === entry.sequence);
    const sameEvent = kept?.event === entry.event;
    const noDup =
      durableNonGap.length === 1 &&
      kept !== undefined &&
      kept.kind === entry.kind &&
      kept.read === true &&
      sameEvent;
    const nonGapSeqs = durableNonGap.map((e) => e.sequence);
    must('no new non-gap event', noDup, j({ nonGap: nonGapSeqs, sameEvent }));
    const seqs = [preRestart.nextSequence, postSnap.nextSequence];
    const fileOk =
      postSnap.nextSequence >= preRestart.nextSequence && postSnap.file.hex === refSnap.file.hex;
    must('no id reset; same keyed file', fileOk, j([seqs, postSnap.file.name]));
    results.durable.postRestart = {
      nextSequence: postSnap.nextSequence,
      entries: postSnap.entries.map((e) => ({
        id: `inbox-${e.sequence}`,
        kind: e.kind,
        read: e.read,
        afterGap: e.afterGap === null ? null : e.afterGap.reason,
      })),
    };

    await s2.capture();
    fs.renameSync(shot(), shotOf(2));
    fs.chmodSync(shotOf(2), 0o600); // the helper writes 0644; evidence must be private
    checkPrivate(shotOf(2));
    snapshotFile(postSnap.file.path, path.join(sessionDir(2), 'store-after-restart.json'));
    say('session 2 evidence captured (screenshot + store snapshot)', true, sessionDir(2));
    must('app pid 2 alive before close', s2.appAlive() === true, j(s2.pid));
    const closed2out = await s2.close();
    closed2 = true;
    results.attempts[1].result = 'closed';
    must('pid 2 gone after close', closed2out.pidGone === true, j(closed2out.pidGone));
    results.pids.pid2Gone = true;
    // Session 2's slice of the append-only driver log ('a' mode, copied before fixture close).
    fs.writeFileSync(
      path.join(sessionDir(2), 'driver.log'),
      fs.readFileSync(driverLog).subarray(logOffset),
      { mode: 0o600 },
    );
    checkPrivate(path.join(sessionDir(2), 'driver.log'));
    results.requests = {
      total: fixture.routes.length,
      unexpected: unexpected(fixture),
      applicationReads: fixture.applicationReads,
      heldReadsTotal: heldReads(fixture),
      heldReadsSession2: heldReads(fixture) - preRestart.heldReads,
    };
    must('whole-run routes all 200', unexpected(fixture).length === 0, j(unexpected(fixture)));
    exitCode = assertions.some((a) => !a.ok) ? 1 : 0;
  } catch (cause) {
    results.stageError = `${cause.name}: ${cause.message || String(cause)}`;
    if (cause instanceof Stop) console.error(`stopped: ${cause.message}`);
    else console.error(cause.stack ?? String(cause));
    const pending = results.attempts.find((a) => a.result === null && a.error === null);
    if (pending) pending.error = results.stageError;
    // Failure-path evidence, recorded while the fixture is still open: the request ledger,
    // then the RAW store bytes FIRST (snapshotRawStore never decodes — even a malformed
    // store leaves byte-identical evidence), then a best-effort decode whose refusal is an
    // explicit evidence error — app data is never repaired.
    try {
      results.requests = {
        total: fixture.routes.length,
        unexpected: unexpected(fixture),
        applicationReads: fixture.applicationReads,
        heldReadsTotal: heldReads(fixture),
      };
      const open = s2 !== null && !closed2 ? 2 : 1;
      const storePath = path.join(sessionDir(open), 'store-on-failure.json');
      const raw = snapshotRawStore(fixture.dataRoot, storePath);
      results.failureStoreSnapshot = raw === null ? null : storePath;
      if (raw === null) results.failureEvidenceError = 'no keyed store file existed at failure';
      else
        try {
          const latest = decodeStore(fixture.dataRoot);
          if (latest !== null) results.observations.latest = latest.observations;
        } catch (decodeCause) {
          results.failureEvidenceError = `store decode refused (raw bytes preserved): ${decodeCause.name}: ${decodeCause.message}`;
        }
    } catch (evidenceCause) {
      results.failureEvidenceError = `${evidenceCause.name}: ${evidenceCause.message}`;
    }
    // Failure-moment screen: the still-open session's rendering is kept before cleanup.
    const open = s2 !== null && !closed2 ? s2 : s1 !== null && !closed1 ? s1 : null;
    if (open !== null) {
      try {
        await open.capture();
        const n = open === s2 ? 2 : 1;
        fs.renameSync(shot(), path.join(sessionDir(n), 'failure.png'));
        fs.chmodSync(path.join(sessionDir(n), 'failure.png'), 0o600);
        checkPrivate(path.join(sessionDir(n), 'failure.png'));
        results.failureShot = path.join(sessionDir(n), 'failure.png');
      } catch (shotCause) {
        results.failureShotError = `${shotCause.name}: ${shotCause.message}`;
      }
    }
    exitCode = assertions.some((a) => !a.ok) ? 1 : 3;
  } finally {
    // Ordered cleanup: close attempted sessions, collect every evidence copy (logs, the raw
    // owned Inbox snapshot, the request ledger) while the fixture root still exists, and
    // only THEN remove the root; every literal failure is preserved and forces nonzero exit.
    try {
      if (s2 !== null && !closed2) await s2.close();
    } catch (cause) {
      results.cleanup.session2 = `${cause.name}: ${cause.message}`;
    }
    try {
      if (s1 !== null && !closed1) await s1.close();
    } catch (cause) {
      results.cleanup.session1 = `${cause.name}: ${cause.message}`;
    }
    try {
      if (fs.existsSync(driverLog)) {
        // Only ATTEMPTED sessions keep evidence; the append-only log is sliced at the
        // archived offset (valid: startDriverGroup opens 'a', copied before root removal).
        for (let n = 1; n <= results.attempts.length; n += 1) {
          const log = path.join(sessionDir(n), 'driver.log');
          if (!fs.existsSync(log)) {
            const whole = fs.readFileSync(driverLog);
            fs.writeFileSync(log, n === 1 ? whole : whole.subarray(logOffset), { mode: 0o600 });
            checkPrivate(log);
          }
        }
        const storeAtClose = path.join(evidenceDir, 'store-at-close.json');
        const raw = snapshotRawStore(fixture.dataRoot, storeAtClose);
        if (raw === null) results.requests.storeAtCloseMissing = true;
        else {
          results.requests.storeAtClose = storeAtClose;
          results.requests.storeAtCloseName = raw.name;
          try {
            const finalStore = decodeStore(fixture.dataRoot);
            if (finalStore !== null) results.observations.atClose = finalStore.observations;
          } catch (decodeCause) {
            // A close-time decode refusal is an explicit cleanup error (nonzero verdict);
            // the raw bytes above are already preserved and app data is never healed.
            results.cleanup.evidence = `store decode refused at close (raw bytes preserved): ${decodeCause.name}: ${decodeCause.message}`;
          }
        }
      } else results.cleanup.evidence = 'driver log missing at cleanup';
    } catch (cause) {
      results.cleanup.evidence = `${cause.name}: ${cause.message}`;
    }
    try {
      await fixture.close();
    } catch (cause) {
      results.cleanup.fixture = `${cause.name}: ${cause.message}`;
    }
    if (exitCode === 0 && Object.values(results.cleanup).some((v) => v !== null)) exitCode = 3;
    results.exit = exitCode;
    results.overall = exitCode === 0 ? 'passed' : 'failed';
    const resultPath = path.join(evidenceDir, 'results.json');
    fs.writeFileSync(resultPath, `${JSON.stringify(results, null, 2)}\n`, { mode: 0o600 });
    const passed = assertions.filter((a) => a.ok).length;
    console.log(
      `inbox-restart ${results.overall}: ${passed}/${assertions.length}, exit ${exitCode}`,
    );
    console.log(`evidence: ${evidenceDir} (${resultPath})`);
  }
  process.exit(exitCode);
}

await main();
