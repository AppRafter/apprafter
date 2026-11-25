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
//   bun e2e/native/access-journey.mjs --application <abs built binary> [--inbox-reach]
// Exits 0 passed · 1 assertion/scenario failure · 2 usage · 3 startup/cleanup failure.
//
// WI-1048 adds one OPT-IN scenario behind --inbox-reach: the B89/B91
// reach-flap walk on the VISIBLE Inbox, in its own one-session run of this
// same file (same owned display/bus/fixture shapes, the same harness — no
// new machinery, no production edits, no fake clock). The default
// invocation above — the accepted WI-999 walk — is untouched by it. See
// inboxReachWalk below for the stage list.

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

// ── WI-1048's opt-in --inbox-reach scenario: its own constants. ──
const BELL = 'button.icon-btn[aria-label^="Notifications"]'; // the title bar's bell (WI-793)
const PANEL = 'section.inbox-panel';
const ROWS_SEL = `${PANEL} div.inbox-row`;
const ENTER = '\uE007'; // W3C element send-keys: focuses the control, then presses Enter
const INBOX_TITLE = 'Notifications';
const OFFLINE_TITLE = `${TARGET} became unreachable`; // notifier/words.rs offline_words
const BACK_ONLINE_TITLE = `${TARGET} is reachable again`; // words.rs back_online_words
const REFUSED_BODY = 'the cluster API refused access'; // the Unauthorized reach's own body
// notifier/inbox_reach.rs's overlay line and its FIXED folding window (the
// elapsed check reads the app's OWN persisted stamps — no fake clock here).
const episodesLine = (n) => `${n} offline episode${n === 1 ? '' : 's'}.`;
const WINDOW_MS = 10 * 60 * 1000;
const OBS_BOUND = 150_000; // one confirmed notifier reading: the next ≤60 s cycle + its read
const TWO_READS_BOUND = 240_000; // two distinct 60 s-apart readings + the persisted fact
const RECOVER_BOUND = 150_000;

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
  let inboxReach = false;
  for (let i = 0; i < argv.length; i += 1) {
    if (argv[i] === '--application') [application, i] = [argv[i + 1] ?? null, i + 1];
    else if (argv[i]?.startsWith('--application=')) application = argv[i].slice(15);
    else if (argv[i] === '--inbox-reach') inboxReach = true;
    else return console.error(`unknown argument: ${argv[i]}`) || null;
  }
  if (!application || !path.isAbsolute(application)) {
    console.error(
      'usage: bun e2e/native/access-journey.mjs --application <absolute built binary> [--inbox-reach] (--application missing or relative)',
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
  return { application, inboxReach };
}

/** The visible Inbox's DOM as one bounded JSON view (one WebDriver roundtrip):
    the shown panel's rows (id/kind/read/target/words), the bell's own count
    words, and the empty state. Hidden Activity content is excluded by the
    same offsetParent rule the Overview probe uses. */
const INBOX_PROBE = `const visible = (el) => !!(el && el.offsetParent !== null);
const panel = [...document.querySelectorAll('section.inbox-panel')].find(visible) ?? null;
const rows = panel
  ? [...panel.querySelectorAll('div.inbox-row')].map((r) => ({
      id: r.getAttribute('data-id'),
      kind: r.getAttribute('data-kind'),
      read: r.getAttribute('data-read') !== null,
      target: r.getAttribute('data-target'),
      title: (r.querySelector('.inbox-row-title')?.textContent ?? '').trim(),
      body: (r.querySelector('.inbox-row-body')?.textContent ?? '').trim(),
    }))
  : [];
const bell = document.querySelector('button.icon-btn[aria-label^="Notifications"]');
return JSON.stringify({
  panelShown: panel !== null,
  rows,
  bell: bell === null ? null : bell.getAttribute('aria-label'),
  emptyTitles: panel
    ? [...panel.querySelectorAll('.state-title')]
        .filter(visible)
        .map((e) => (e.textContent ?? '').trim())
    : [],
});`;

/**
 * WI-1048 — the B89/B91 reach-flap scenario on the VISIBLE Inbox, opt-in via
 * --inbox-reach. The accepted WI-999 walk stays the default and never runs
 * on this path; this is its own one-session run of the same file with the
 * same owned shapes (same fixture, bus, unlock, cleanup — no new machinery):
 *
 *   unlock → Targets, and the cluster tab is NEVER opened. With no
 *   foreground read tab the notifier's own 60 s status cycle is the ONLY
 *   reader of the loopback API, so the fixture's PlatformStack ledger IS
 *   the notifier's served-read ledger; every phase verdict cross-checks a
 *   ledger serve against the app's OWN durable observation stamp.
 *
 *   R0 healthy baseline  the first confirmed notifier reading is healthy,
 *                        the durable Inbox is empty, the bell says zero
 *                        unread, and the VISIBLE Inbox — opened through the
 *                        bell's own Enter activation, the view's focus
 *                        effect as the shown gate — is empty.
 *   R1 one transient bad one fixture 401 over exactly ONE confirmed
 *                        notifier reading, then healthy again: no durable
 *                        row, no visible row, still zero unread — one bad
 *                        reading never announces an outage.
 *   R2 sustained loss    the 401 held across TWO distinct confirmed
 *                        readings mints the offline fact, persisted at
 *                        once (episodeCount 1, open) and shown as ONE row
 *                        in the product's own refused-credentials words.
 *   R3 recovery          healthy again: the SAME row flips in place to the
 *                        back-online words carrying the "1 offline
 *                        episode." line — recovery is the episode's own
 *                        state, never a second row.
 *   R4 second episode    another 401 episode inside the product's own
 *                        ten-minute window (judged by the app's own
 *                        persisted stamps): still ONE row, same id, now
 *                        "2 offline episodes." — combined, not duplicated.
 *
 * Every verdict quotes the OBSERVED DOM and the app's OWN persisted
 * snapshot (inbox-proof.mjs's strict read-only decoder, plus raw byte
 * copies of the store at the two durable milestones); every phase flip is
 * the fixture's in-memory switch riding the app's own live cadence — no
 * injected IPC, no invented native event, no HTTP control route, no real
 * accounts, no host display, no network beyond the owned loopback.
 */
async function inboxReachWalk({ app, fixture, evidence, results, say }) {
  const attr = (id, name) => app.query('GET', `/element/${id}/attribute/${name}`);
  const probe = async () =>
    JSON.parse((await app.query('POST', '/execute/sync', { script: INBOX_PROBE, args: [] })) ?? '{}');
  const obsOf = (snap) => snap.observations.find((o) => o.target === TARGET) ?? null;
  const ledgers = () => ({ platformReads: fixture.platformReads.slice(-8) });
  const trimDurable = (snap) => ({
    file: snap.file.name,
    nextSequence: snap.nextSequence,
    entries: snap.entries.map((e) => ({
      sequence: e.sequence,
      at: e.at,
      read: e.read,
      kind: e.kind,
      eventTarget: e.eventTarget,
      eventFoundAt: e.eventFoundAt,
      flap: e.flap,
    })),
    observations: snap.observations.map((o) => ({
      target: o.target,
      epoch: o.epoch,
      checkedAt: o.checkedAt,
      lastContact: o.lastContact,
    })),
  });
  // The app's OWN durable wait: a missing file is the retryable "not yet";
  // a structural refusal throws fatal and escapes waitFor at once.
  const durableWait = (predicate, bound, what) =>
    waitFor(
      async () => {
        const snap = decodeStore(fixture.dataRoot);
        return snap !== null && predicate(snap) ? snap : false;
      },
      bound,
      what,
    );
  // The Inbox view is shown exactly when its own focus effect put the caret
  // on the page title (InboxView's shown guard) — the accepted WI-846 gate.
  const waitInboxShown = () =>
    waitFor(
      async () => {
        const active = await app.query('GET', '/element/active');
        const id = active?.[W3C_ELEMENT] ?? active?.ELEMENT;
        if (id === undefined) return false;
        return (await app.query('GET', `/element/${id}/property/textContent`)) === INBOX_TITLE;
      },
      30_000,
      'the Inbox view shown (its page title focused)',
    );
  const shot = async (name) => {
    try {
      await app.captureTo(path.join(evidence, name));
    } catch {
      console.log(`${name} screenshot unavailable`);
    }
  };
  const record = (name, extra) => {
    const snap = decodeStore(fixture.dataRoot);
    results.stages[name] = {
      ...(results.stages[name] ?? {}),
      ledgers: ledgers(),
      durable: snap === null ? null : trimDurable(snap),
      ...(extra ?? {}),
    };
  };
  // Wait until the VISIBLE Inbox shows what the stage needs; on a timeout
  // the last seen view is recorded, then the failure propagates (the walk
  // stops at the first gap, like the accepted stages).
  const waitRowSeen = async (name, want, bound) => {
    try {
      return await waitFor(
        async () => {
          const view = await probe();
          return view.panelShown && want(view) ? view : false;
        },
        bound,
        `the visible Inbox (${name})`,
      );
    } catch (cause) {
      results.stages[name] = {
        ...(results.stages[name] ?? {}),
        view: await probe().catch(() => null),
      };
      throw cause;
    }
  };

  // R0 — the healthy baseline.
  const r0Snap = await durableWait(
    (snap) => {
      const o = obsOf(snap);
      return snap.entries.length === 0 && o !== null && o.checkedAt !== null;
    },
    OBS_BOUND,
    'the healthy notifier baseline (one confirmed reading, no Inbox row)',
  );
  record('r0-baseline');
  const r0Healthy =
    fixture.platformReads.some((r) => r.state === 'ok') &&
    fixture.routes.every((r) => r.status === 200);
  say(
    'the notifier\u2019s first confirmed reading served the healthy phase',
    r0Healthy,
    JSON.stringify(ledgers()),
  );
  const bellLabel0 = await waitFor(
    async () => {
      const label = await attr(await app.find(BELL), 'aria-label');
      return label === 'Notifications' ? label : false;
    },
    30_000,
    'the bell\u2019s zero-unread label',
  );
  say('the bell starts at zero unread', bellLabel0 === 'Notifications', bellLabel0);
  const bell = await app.find(BELL);
  await app.query('POST', `/element/${bell}/value`, { text: ENTER });
  await waitInboxShown();
  const view0 = await probe();
  record('r0-baseline', { view: view0 });
  say(
    'the visible Inbox is empty at the healthy baseline',
    view0.panelShown === true && view0.rows.length === 0 && view0.bell === 'Notifications',
    JSON.stringify({ rows: view0.rows, bell: view0.bell, empty: view0.emptyTitles }),
  );
  await shot('r0-baseline.png');

  // R1 — ONE transient bad reading never announces an outage.
  const flip1Ord = fixture.platformReads.length;
  const flip1At = Date.now();
  fixture.setPlatformState('unauthorized');
  results.stages['r1-transient'] = { flippedAt: flip1At, flipOrdinal: flip1Ord };
  const served1 = await waitFor(
    async () => {
      const bad = fixture.platformReads.filter(
        (r) => r.ordinal > flip1Ord && r.state === 'unauthorized',
      );
      if (bad.length === 0) return false;
      const snap = decodeStore(fixture.dataRoot);
      const o = snap === null ? null : obsOf(snap);
      return o !== null && o.checkedAt !== null && o.checkedAt > flip1At
        ? { badServes: bad.length, checkedAt: o.checkedAt }
        : false;
    },
    OBS_BOUND,
    'the first confirmed notifier reading of the 401',
  );
  const healedAt = Date.now();
  fixture.setPlatformState('ok');
  // The very next confirmed notifier reading is healthy again: an 'ok'
  // serve AFTER the flip back whose observation then committed. After it,
  // whatever the Inbox shows is final for this episode.
  const healed = await waitFor(
    async () => {
      const okServe = fixture.platformReads.some(
        (r) => r.ordinal > flip1Ord && r.state === 'ok',
      );
      const snap = decodeStore(fixture.dataRoot);
      const o = snap === null ? null : obsOf(snap);
      return okServe && o !== null && o.checkedAt > healedAt ? o.checkedAt : false;
    },
    OBS_BOUND,
    'the healthy notifier reading after the flip back',
  );
  const view1 = await probe();
  const snap1 = decodeStore(fixture.dataRoot);
  record('r1-transient', { view: view1, served: served1, healedAt: healed });
  say(
    'exactly ONE bad notifier reading was served before the flip back',
    served1.badServes === 1,
    JSON.stringify(served1),
  );
  say(
    'one transient bad reading announces nothing: no durable row, no visible row',
    snap1.entries.length === 0 && view1.rows.length === 0,
    JSON.stringify({ durableEntries: snap1.entries.length, rows: view1.rows }),
  );
  say(
    'the bell still reports zero unread after the transient reading',
    view1.bell === 'Notifications',
    view1.bell,
  );
  await shot('r1-transient.png');

  // R2 — sustained loss is reported: TWO distinct confirmed bad readings.
  const flip2Ord = fixture.platformReads.length;
  const flip2At = Date.now();
  fixture.setPlatformState('unauthorized');
  results.stages['r2-offline'] = { flippedAt: flip2At, flipOrdinal: flip2Ord };
  const r2Snap = await durableWait(
    (snap) => {
      const o = obsOf(snap);
      return (
        snap.entries.length === 1 &&
        snap.entries[0].kind === 'offline' &&
        snap.entries[0].eventTarget === TARGET &&
        o !== null &&
        o.checkedAt > flip2At
      );
    },
    TWO_READS_BOUND,
    'the persisted offline episode after two bad notifier readings',
  );
  const badServes2 = fixture.platformReads.filter(
    (r) => r.ordinal > flip2Ord && r.state === 'unauthorized',
  ).length;
  const entry2 = r2Snap.entries[0];
  const anchorAt = entry2.eventFoundAt;
  record('r2-offline', { anchorFoundAt: anchorAt });
  say(
    'the sustained loss rode two distinct confirmed notifier readings',
    badServes2 >= 2,
    JSON.stringify({ badServes: badServes2, checkedAt: obsOf(r2Snap).checkedAt }),
  );
  say(
    'the episode persisted at once as ONE aggregate row (episodeCount 1, open)',
    entry2.flap !== null && entry2.flap.episodeCount === 1 && entry2.flap.open === true,
    JSON.stringify(entry2.flap),
  );
  const view2 = await waitRowSeen(
    'r2-offline',
    (v) =>
      v.rows.length === 1 &&
      v.rows[0].kind === 'offline' &&
      v.rows[0].target === TARGET &&
      v.rows[0].read === false &&
      v.rows[0].title === OFFLINE_TITLE &&
      v.rows[0].body === REFUSED_BODY,
    60_000,
  );
  record('r2-offline', { view: view2 });
  say(
    `the visible Inbox shows the ONE offline row (${OFFLINE_TITLE})`,
    view2.rows.length === 1 && view2.rows[0].title === OFFLINE_TITLE,
    JSON.stringify(view2.rows),
  );
  say(
    'the lone offline keeps the plain refused words (no episode line yet)',
    view2.rows[0].body === REFUSED_BODY,
    view2.rows[0].body,
  );
  say(
    'the bell counts the one unread episode',
    view2.bell === 'Notifications, 1 unread',
    view2.bell,
  );
  await shot('r2-offline.png');
  snapshotRawStore(fixture.dataRoot, path.join(evidence, 'r2-store-raw.json'));

  // R3 — recovery folds into the SAME row, in place.
  const flip3Ord = fixture.platformReads.length;
  const flip3At = Date.now();
  fixture.setPlatformState('ok');
  results.stages['r3-back-online'] = { flippedAt: flip3At, flipOrdinal: flip3Ord };
  const r3Snap = await durableWait(
    (snap) => snap.entries.length === 1 && snap.entries[0].kind === 'back_online',
    RECOVER_BOUND,
    'the back-online fact folded into the same persisted row',
  );
  const okServes3 = fixture.platformReads.filter(
    (r) => r.ordinal > flip3Ord && r.state === 'ok',
  ).length;
  record('r3-back-online');
  say(
    'the recovery rode a confirmed reached notifier reading',
    okServes3 >= 1,
    JSON.stringify(ledgers()),
  );
  const row2Id = view2.rows[0].id;
  const view3 = await waitRowSeen(
    'r3-back-online',
    (v) =>
      v.rows.length === 1 &&
      v.rows[0].id === row2Id &&
      v.rows[0].kind === 'back_online' &&
      v.rows[0].read === false &&
      v.rows[0].title === BACK_ONLINE_TITLE &&
      v.rows[0].body === episodesLine(1),
    60_000,
  );
  record('r3-back-online', { view: view3 });
  say(
    'the recovery flipped the SAME row in place (one row, unchanged id)',
    view3.rows.length === 1 && view3.rows[0].id === row2Id,
    JSON.stringify({ rows: view3.rows.map((r) => r.id), expected: row2Id }),
  );
  say(
    `the row speaks the back-online words with the "${episodesLine(1)}" line`,
    view3.rows[0].title === BACK_ONLINE_TITLE && view3.rows[0].body === episodesLine(1),
    JSON.stringify({ title: view3.rows[0].title, body: view3.rows[0].body }),
  );
  say(
    'the row stays unread and the bell still counts one',
    view3.rows[0].read === false && view3.bell === 'Notifications, 1 unread',
    JSON.stringify({ read: view3.rows[0].read, bell: view3.bell }),
  );
  await shot('r3-back-online.png');

  // R4 — a second episode inside the product's own window: combined, not duplicated.
  const flip4Ord = fixture.platformReads.length;
  const flip4At = Date.now();
  fixture.setPlatformState('unauthorized');
  results.stages['r4-second-episode'] = { flippedAt: flip4At, flipOrdinal: flip4Ord };
  const r4Snap = await durableWait(
    (snap) =>
      snap.entries.length === 1 &&
      snap.entries[0].kind === 'offline' &&
      snap.entries[0].flap !== null &&
      snap.entries[0].flap.episodeCount === 2,
    TWO_READS_BOUND,
    'the second offline episode folded into the same persisted row',
  );
  const entry4 = r4Snap.entries[0];
  const elapsed = entry4.eventFoundAt - anchorAt;
  record('r4-second-episode', { anchorFoundAt: anchorAt, elapsedWindowMs: elapsed });
  const badServes4 = fixture.platformReads.filter(
    (r) => r.ordinal > flip4Ord && r.state === 'unauthorized',
  ).length;
  say(
    'the second episode rode two more confirmed bad readings',
    badServes4 >= 2,
    JSON.stringify({ badServes: badServes4, checkedAt: obsOf(r4Snap).checkedAt }),
  );
  say(
    'the second episode landed inside the product window, by the app\u2019s own stamps',
    elapsed > 0 && elapsed < WINDOW_MS,
    `${elapsed} ms of the ${WINDOW_MS} ms window`,
  );
  const view4 = await waitRowSeen(
    'r4-second-episode',
    (v) =>
      v.rows.length === 1 &&
      v.rows[0].id === row2Id &&
      v.rows[0].kind === 'offline' &&
      v.rows[0].read === false &&
      v.rows[0].title === OFFLINE_TITLE &&
      v.rows[0].body.includes(REFUSED_BODY) &&
      v.rows[0].body.includes(episodesLine(2)),
    60_000,
  );
  record('r4-second-episode', { view: view4 });
  say(
    'repeated episodes combined: still ONE row with the same id',
    view4.rows.length === 1 && view4.rows[0].id === row2Id,
    JSON.stringify({ rows: view4.rows.map((r) => r.id), expected: row2Id }),
  );
  say(
    `the row now carries "${episodesLine(2)}" on the refused words`,
    view4.rows[0].title === OFFLINE_TITLE &&
      view4.rows[0].body.includes(REFUSED_BODY) &&
      view4.rows[0].body.includes(episodesLine(2)),
    JSON.stringify({ title: view4.rows[0].title, body: view4.rows[0].body }),
  );
  say(
    'still one unread episode in the bell (no duplicate row)',
    view4.rows[0].read === false && view4.bell === 'Notifications, 1 unread',
    JSON.stringify({ read: view4.rows[0].read, bell: view4.bell }),
  );
  await shot('r4-second-episode.png');
  snapshotRawStore(fixture.dataRoot, path.join(evidence, 'r4-store-raw.json'));

  // The one process end-to-end, for this scenario too.
  say(
    `the app pid ${app.pid} is still the same live process`,
    app.pid === results.appPid && app.appAlive(),
    String(app.pid),
  );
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
    scope: args.inboxReach
      ? 'WI-1048 native reach-flap scenario: one real test-build window\u2019s visible Inbox through a transient 401, sustained loss, recovery and a folded second episode on owned Xvfb + private bus'
      : 'WI-999 native access journey: one real test-build window through 403, 401 and recovery on owned Xvfb + private bus',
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

    // The opt-in branch (WI-1048): only with --inbox-reach. The accepted
    // walk in the else below keeps its exact prior code and shape.
    if (args.inboxReach) {
      await inboxReachWalk({ app, fixture, evidence, results, say });
    } else {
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
    }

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
