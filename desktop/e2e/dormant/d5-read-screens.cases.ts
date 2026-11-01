// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// WRITTEN ONLY — the dormant D.5 read-screen Playwright cases (WI-684; Root530 B78/B80/B81/B82).
// This file is NOT collected: Playwright's default testMatch (`**/*.@(spec|test).?(c|m)[jt]s?(x)`)
// never matches `*.cases.ts`, the config's `testDir: '.'` adds no override, no collected spec
// imports this module, and nothing here runs at import time (type-only imports; the exported
// registration below is only ever a function — no top-level `test`/`describe` call, no skip
// dressed up as a pass, no driver implementation, no route/query flag, no CI or config change).
// It only has to compile under the project's strict `tsc`; no case body executes here, and a
// future run that never happened must never be reported as a pass.
//
// Dormant until WI-532/B86 ships the real pieces this file only NAMES, never implements:
//   - a D5 mock driver behind `D5ReadScreensDriver` (fixture injection, read/op trace, control
//     clock, window visibility, tab activity, the mock lock gate, late completion) — every
//     method is a DRIVER REQUIREMENT for the future implementer, not a transport;
//   - a mock-only ReadTabPreview mount (`createReadTabPreviewOwner` + unlocked gate) — the
//     frame stays out of App/Shell/sections.screen; the dormant app renders no D5 screen now;
//   - the 52 genuine native handlers (WI-532/B86/513).
//
// Honest data: positive fixture ids are closed-key references into the generated Core pack
// `H1_SCREEN_FIXTURES` (`src/ipc/generated/fixtures/h1-screens.ts`); the type queries below
// turn any invented id into a compile error, and no report, envelope or wire value is built,
// relabelled or modified here. The new Core matrix cases stay unavailable until their genuine
// producer lands; no machine-SKU positive case is invented while the pack carries none. All
// interaction copy is the screens' actual accessible text ('Overview', 'Nodes', 'Platform',
// 'Live', 'Refresh', 'Node inspection', 'Refresh inspection'), never CLI command names.
import type { Page } from '@playwright/test';

/** The generated Core pack's own id unions: closed keys, so a typo is a compile error. */
type H1Pack = typeof import('../../src/ipc/generated/fixtures/h1-screens').H1_SCREEN_FIXTURES;
/** Playwright's `expect` as the future spec passes it in — this file imports no runtime. */
type Expect = typeof import('@playwright/test').expect;

type StatusFixtureId = keyof H1Pack['status'];
type TopFixtureId = keyof H1Pack['top'];
type PlatformFixtureId = keyof H1Pack['platform'];
type NodeFixtureId = keyof H1Pack['node'];

/** The three read sections the preview frame serves (state/readTab's `D5ReadTabSection`). */
export type D5ReadSection = 'overview' | 'nodes' | 'platform';

/** One read or node operation the frame started, as the future driver observed it. */
export interface D5ReadTraceEntry {
  readonly kind: 'status' | 'top' | 'platform' | 'node-start' | 'node-cancel' | 'read-cancel';
  readonly id: string;
}

/** How a future driver settles one pending read; `value` serves the injected fixture as is. */
export type D5PendingOutcome =
  | { readonly kind: 'value' }
  | { readonly kind: 'refusal'; readonly reason: string }
  | { readonly kind: 'cancel' };

/**
 * DRIVER REQUIREMENT — the whole point of the registration contract. The future mock driver
 * (WI-532/B86) implements exactly this surface; nothing in this file implements any of it,
 * passes a fake, or auto-invokes it. Capabilities stay minimal: one fixture per family, no
 * huge RPC clones, no default backend and no throw-unimplemented auto-invocation.
 */
export interface D5ReadScreensDriver {
  /** Render the frame with an unlocked owner bound to the scenario's genuine fixture ids. */
  mount(): Promise<void>;
  /** Control clock: set the app's `now`, for ages and freshness words. */
  setNow(ms: number): Promise<void>;
  /** Window visibility along the real event path, not a synthetic flag. */
  setWindowVisible(visible: boolean): Promise<void>;
  /** Tab activity along the real event path. */
  setTabActive(active: boolean): Promise<void>;
  /** The mock lock gate — no real PAM/Hello/SSH. The next mount is a new scope and owner. */
  lock(): Promise<void>;
  /** Every read/op started so far, in order, with the driver's own ids. */
  trace(): Promise<readonly D5ReadTraceEntry[]>;
  /** Settle one pending read; an unknown id is inert (that is the abort-before-start path). */
  completePending(id: string, outcome: D5PendingOutcome): Promise<void>;
  /** End the owner's scope; idempotent; every later call on the closed driver is inert. */
  close(): Promise<void>;
}

/** The genuine Core fixture ids the future driver serves for one case. */
export interface D5CaseFixtures {
  readonly status?: StatusFixtureId;
  readonly top?: TopFixtureId;
  readonly platform?: PlatformFixtureId;
  readonly node?: NodeFixtureId;
}

/** One dormant case: real body, real labels, real pack ids — run only by a future caller. */
export interface D5ReadScreenCase {
  readonly id: string;
  /** Root530's scope tag, where the packet maps one: B78 gates, B80 aborts, B81 shared top, B82 once. */
  readonly bRef?: 'B78' | 'B80' | 'B81' | 'B82';
  readonly section: D5ReadSection;
  readonly title: string;
  readonly fixtures: D5CaseFixtures;
  /** Controls the case needs that no shipped mock provides yet — honest gaps, never fakes. */
  readonly driverRequirements?: readonly string[];
  run(args: D5CaseRunArgs): Promise<void>;
}

export interface D5CaseRunArgs {
  readonly page: Page;
  readonly expect: Expect;
  readonly driver: D5ReadScreensDriver;
  readonly scenario: D5ReadScreenCase;
}

/**
 * The future spec bridges Playwright's `test` to this, keeping this file free of any runtime
 * import, and its factory receives the run's own `page` so the mount uses that same page
 * with no globals:
 * `registerD5ReadScreenCases((title, run) => test(title, ({ page }) => run({ page, expect })), (scenario, page) => buildDriver(scenario, page));`
 */
export type D5ReadScreensRegistrar = (
  title: string,
  run: (args: { readonly page: Page; readonly expect: Expect }) => Promise<void>,
) => void;

/**
 * The ONLY entry point: calling it is the future spec's job, with a real driver. Not calling
 * it is what keeps every case below dormant — no default driver exists, none is invented.
 */
export function registerD5ReadScreenCases(
  register: D5ReadScreensRegistrar,
  buildDriver: (scenario: D5ReadScreenCase, page: Page) => Promise<D5ReadScreensDriver>,
): void {
  for (const scenario of D5_READ_SCREEN_CASES) {
    register(`D5 read screens: ${scenario.id} — ${scenario.title}`, async ({ page, expect }) => {
      const driver = await buildDriver(scenario, page);
      try {
        await driver.mount();
        await scenario.run({ page, expect, driver, scenario });
      } finally {
        await driver.close();
      }
    });
  }
}

/** The inspection card's own Refresh: the 'Refresh inspection' row scopes it away from the header. */
function inspectionRefreshOf(page: Page) {
  return page
    .getByRole('heading', { name: 'Node inspection', exact: true })
    .locator('..')
    .getByRole('button', { name: 'Refresh', exact: true });
}

/** The first shown-Nodes ask's id, or an honest failure — never a fake id. */
async function firstNodeAsk(driver: D5ReadScreensDriver): Promise<string> {
  const asks = (await driver.trace()).filter((entry) => entry.kind === 'node-start');
  const first = asks[0];
  if (first === undefined) throw new Error('the shown Nodes ask is missing from the trace');
  return first.id;
}

export const D5_READ_SCREEN_CASES: readonly D5ReadScreenCase[] = [
  {
    id: 'b78-overview-primary-failed-hides-ready-top',
    bRef: 'B78',
    section: 'overview',
    title: 'a failed primary status hides the otherwise-ready Top facts',
    fixtures: { status: 'status-ctor-store-refused', top: 'top-measured-with-other' },
    async run({ page, expect }) {
      await expect(page.getByRole('radio', { name: 'Overview' })).toBeChecked();
      for (const card of ['Health', 'Applications', 'Backups', 'Platform', 'Resources']) {
        await expect(page.getByRole('heading', { name: card, exact: true })).toBeHidden();
      }
    },
  },
  {
    id: 'b78-overview-secondary-top-failure-localizes',
    bRef: 'B78',
    section: 'overview',
    title: 'a failed secondary Top stays local and never forces the page unreachable',
    fixtures: { status: 'status-healthy', top: 'top-store-refused' },
    async run({ page, expect }) {
      await expect(page.getByRole('heading', { name: 'Health', exact: true })).toBeVisible();
      await expect(page.getByRole('heading', { name: 'Resources', exact: true })).toBeVisible();
      await expect(page.getByRole('heading', { name: 'Applications', exact: true })).toBeVisible();
    },
  },
  {
    id: 'b82-nodes-primary-failed-hides-facts-one-ask',
    bRef: 'B82',
    section: 'nodes',
    title: 'a failed Nodes read hides cached and inspection facts, with at most one ask',
    fixtures: { top: 'top-unreachable', node: 'node-active-full' },
    async run({ page, expect, driver }) {
      await page.getByRole('radio', { name: 'Nodes' }).click();
      await expect(
        page.getByRole('heading', { name: 'Node inspection', exact: true }),
      ).toBeHidden();
      await expect(page.getByRole('heading', { name: 'Machine', exact: true })).toBeHidden();
      const asks = (await driver.trace()).filter((entry) => entry.kind === 'node-start');
      expect(asks.length).toBeLessThanOrEqual(1);
    },
  },
  {
    id: 'platform-facts-only-raw-conditions',
    section: 'platform',
    title: 'Platform shows raw reported facts and no inferred healthy-of-total summary',
    fixtures: { platform: 'platform-stack' },
    async run({ page, expect }) {
      await page.getByRole('radio', { name: 'Platform' }).click();
      await expect(page.getByRole('heading', { name: 'Version', exact: true })).toBeVisible();
      await expect(page.getByRole('heading', { name: 'Availability', exact: true })).toBeVisible();
      await expect(page.getByRole('table', { name: 'Conditions' })).toBeVisible();
      await expect(page.getByText(/healthy of \d+/i)).toHaveCount(0);
    },
  },
  {
    id: 'unknown-not-zero',
    section: 'overview',
    title: 'an unmeasured read shows ? and never a fabricated 0',
    fixtures: { status: 'status-healthy', top: 'top-unmeasured-with-other' },
    async run({ page, expect }) {
      await expect(page.getByText('?', { exact: true }).first()).toBeVisible();
      await expect(page.getByText(/^0 of\b/)).toHaveCount(0);
    },
  },
  {
    id: 'b81-shared-top-one-owner-across-pages',
    bRef: 'B81',
    section: 'overview',
    title: 'section cycles share the one top read and re-read nothing',
    fixtures: { status: 'status-healthy', top: 'top-measured-with-other' },
    async run({ page, expect, driver }) {
      await page.getByRole('radio', { name: 'Nodes' }).click();
      await page.getByRole('radio', { name: 'Overview' }).click();
      await page.getByRole('radio', { name: 'Nodes' }).click();
      const reads = (await driver.trace()).filter(
        (entry) => entry.kind === 'status' || entry.kind === 'top',
      );
      expect(reads.filter((entry) => entry.kind === 'status').length).toBe(1);
      expect(reads.filter((entry) => entry.kind === 'top').length).toBe(1);
    },
  },
  {
    id: 'live-paused-manual-refresh-no-node-op',
    section: 'overview',
    title: 'Pause stops auto queries; the manual Live refresh works without a node op',
    fixtures: { status: 'status-healthy', top: 'top-measured-with-other' },
    async run({ page, expect, driver }) {
      const live = page.getByRole('switch');
      await live.click();
      await expect(page.getByRole('switch', { name: 'Paused' })).toBeVisible();
      await expect(page.getByRole('button', { name: 'Refresh', exact: true })).toBeDisabled();
      await live.click();
      await page.getByRole('button', { name: 'Refresh', exact: true }).click();
      const ops = (await driver.trace()).filter((entry) => entry.kind === 'node-start');
      expect(ops.length).toBe(0);
    },
  },
  {
    id: 'hidden-window-cancels-pending-read-once',
    section: 'overview',
    title: 'a hidden window cancels the pending live read once and keeps the cache',
    fixtures: { status: 'status-healthy', top: 'top-measured-with-other' },
    driverRequirements: ['hiding cancels the pending live read with its exact id'],
    async run({ page, expect, driver }) {
      await page.getByRole('button', { name: 'Refresh', exact: true }).click();
      await driver.setWindowVisible(false);
      const cancels = (await driver.trace()).filter((entry) => entry.kind === 'read-cancel');
      expect(cancels.length).toBe(1);
      await expect(page.getByRole('heading', { name: 'Health', exact: true })).toBeVisible();
    },
  },
  {
    id: 'minimized-paused-policy',
    section: 'overview',
    title: 'a minimized window shows the paused word from the existing UI policy',
    fixtures: { status: 'status-healthy' },
    driverRequirements: ['the pauseHidden false/unknown policy states from the existing UI'],
    async run({ page, expect, driver }) {
      await driver.setWindowVisible(false);
      await expect(page.getByText('Paused', { exact: true }).first()).toBeVisible();
    },
  },
  {
    id: 'focus-no-periodic-inspection-reopen',
    section: 'nodes',
    title: 'focus and timing cycles never reopen the node inspection',
    fixtures: { top: 'top-measured-with-other', node: 'node-active-full' },
    async run({ page, expect, driver }) {
      await page.getByRole('radio', { name: 'Nodes' }).click();
      for (let round = 0; round < 3; round += 1) {
        await driver.setTabActive(false);
        await driver.setTabActive(true);
      }
      const asks = (await driver.trace()).filter((entry) => entry.kind === 'node-start');
      expect(asks.length).toBe(1);
    },
  },
  {
    id: 'first-shown-nodes-once-hide-show-retains',
    section: 'nodes',
    title: 'Nodes asks once on first show; hide and show retain the result and its age',
    fixtures: { top: 'top-measured-with-other', node: 'node-active-full' },
    async run({ page, expect, driver }) {
      await page.getByRole('radio', { name: 'Nodes' }).click();
      const ask = await firstNodeAsk(driver);
      await driver.completePending(ask, { kind: 'value' });
      await expect(page.getByRole('heading', { name: 'Machine', exact: true })).toBeVisible();
      await driver.setWindowVisible(false);
      await driver.setWindowVisible(true);
      await expect(page.getByRole('heading', { name: 'Machine', exact: true })).toBeVisible();
      const asks = (await driver.trace()).filter((entry) => entry.kind === 'node-start');
      expect(asks.length).toBe(1);
    },
  },
  {
    id: 'inspection-starting-truthful-refresh-disabled',
    section: 'nodes',
    title: 'a pending inspection refresh is disabled and keeps the previous result',
    fixtures: { top: 'top-measured-with-other', node: 'node-active-full' },
    async run({ page, expect, driver }) {
      await page.getByRole('radio', { name: 'Nodes' }).click();
      await driver.completePending(await firstNodeAsk(driver), { kind: 'value' });
      await expect(page.getByRole('heading', { name: 'Machine', exact: true })).toBeVisible();
      await inspectionRefreshOf(page).click();
      await expect(inspectionRefreshOf(page)).toBeDisabled();
      await expect(page.getByRole('heading', { name: 'Machine', exact: true })).toBeVisible();
      const asks = (await driver.trace()).filter((entry) => entry.kind === 'node-start');
      expect(asks.length).toBe(2);
    },
  },
  {
    id: 'inspection-refresh-explicit-refusal-keeps-facts',
    section: 'nodes',
    title: 'a refused explicit inspection refresh adds one ask and keeps the old facts',
    fixtures: { top: 'top-measured-with-other', node: 'node-active-full' },
    async run({ page, expect, driver }) {
      await page.getByRole('radio', { name: 'Nodes' }).click();
      await driver.completePending(await firstNodeAsk(driver), { kind: 'value' });
      await inspectionRefreshOf(page).click();
      const asks = (await driver.trace()).filter((entry) => entry.kind === 'node-start');
      expect(asks.length).toBe(2);
      const second = asks[1];
      if (second === undefined) throw new Error('the explicit refresh ask is missing');
      await driver.completePending(second.id, { kind: 'refusal', reason: 'store refused' });
      await expect(page.getByRole('heading', { name: 'Machine', exact: true })).toBeVisible();
    },
  },
  {
    id: 'b80-abort-paths-and-late-answer-inert',
    bRef: 'B80',
    section: 'overview',
    title: 'abort before start and during read cancel the exact id; a late answer is inert',
    fixtures: { status: 'status-healthy', top: 'top-measured-with-other' },
    driverRequirements: ['tab-hide cancels the pending read along the real abort path'],
    async run({ page, expect, driver }) {
      const before = (await driver.trace()).length;
      await driver.completePending('no-such-pending-id', { kind: 'cancel' });
      expect((await driver.trace()).length).toBe(before);
      await page.getByRole('button', { name: 'Refresh', exact: true }).click();
      const pending = (await driver.trace()).filter(
        (entry) => entry.kind === 'status' || entry.kind === 'top',
      );
      const read = pending[pending.length - 1];
      if (read === undefined) throw new Error('the started live read is missing');
      await driver.setTabActive(false);
      const cancels = (await driver.trace()).filter((entry) => entry.kind === 'read-cancel');
      expect(cancels.length).toBe(1);
      expect(cancels[0]?.id).toBe(read.id);
      await driver.completePending(read.id, { kind: 'value' });
      await driver.setTabActive(true);
      await expect(page.getByRole('heading', { name: 'Health', exact: true })).toBeVisible();
      expect((await driver.trace()).filter((entry) => entry.kind === 'status').length).toBe(1);
    },
  },
  {
    id: 'scope-close-retired-handlers-inert',
    section: 'nodes',
    title: 'after the scope closes, retired handlers and a late id start nothing',
    fixtures: { top: 'top-measured-with-other', node: 'node-active-full' },
    async run({ page, expect, driver }) {
      await page.getByRole('radio', { name: 'Nodes' }).click();
      expect((await driver.trace()).filter((entry) => entry.kind === 'node-start').length).toBe(1);
      await driver.close();
      await driver.completePending('late-op-id', { kind: 'value' });
      await driver.setTabActive(true);
      const asks = (await driver.trace()).filter((entry) => entry.kind === 'node-start');
      expect(asks.length).toBe(1);
    },
  },
  {
    id: 'lock-gate-clears-facts-new-owner-one-ask',
    section: 'nodes',
    title: 'the mock lock gate drops cache and node facts; a new unlocked owner asks once',
    fixtures: {
      status: 'status-healthy',
      top: 'top-measured-with-other',
      node: 'node-active-full',
    },
    driverRequirements: ['lock drops the host sync; the next mount is a new unlocked owner'],
    async run({ page, expect, driver }) {
      await page.getByRole('radio', { name: 'Nodes' }).click();
      await driver.completePending(await firstNodeAsk(driver), { kind: 'value' });
      await driver.lock();
      await expect(page.getByRole('heading', { name: 'Machine', exact: true })).toBeHidden();
      await driver.mount();
      await driver.setWindowVisible(true);
      await page.getByRole('radio', { name: 'Nodes' }).click();
      const asks = (await driver.trace()).filter((entry) => entry.kind === 'node-start');
      expect(asks.length).toBe(2);
    },
  },
  {
    id: 'read-id-isolation-stale-owner-inert',
    section: 'overview',
    title: 'every read carries its own id and a stale owner starts nothing new',
    fixtures: { status: 'status-healthy', top: 'top-measured-with-other' },
    driverRequirements: ['a second mounted target scope for real cross-tab isolation'],
    async run({ page, expect, driver }) {
      await page.getByRole('button', { name: 'Refresh', exact: true }).click();
      const reads = (await driver.trace()).filter(
        (entry) => entry.kind === 'status' || entry.kind === 'top',
      );
      expect(new Set(reads.map((entry) => entry.id)).size).toBe(reads.length);
      await driver.close();
      await page.getByRole('radio', { name: 'Platform' }).click();
      expect((await driver.trace()).length).toBe(reads.length);
    },
  },
  {
    id: 'controls-contained-narrow-and-wide',
    section: 'overview',
    title: 'the header controls stay inside the layout at 380 and 1430 wide',
    fixtures: { status: 'status-healthy' },
    async run({ page, expect }) {
      for (const width of [380, 1430]) {
        await page.setViewportSize({ width, height: 800 });
        await expect(page.getByRole('button', { name: 'Refresh', exact: true })).toBeVisible();
        await expect(page.getByRole('radio', { name: 'Overview' })).toBeVisible();
        const box = await page.getByRole('radiogroup', { name: 'Section' }).boundingBox();
        if (box === null) throw new Error('the section picker has no box');
        expect(box.x + box.width).toBeLessThanOrEqual(width);
        await expect(page.getByText('Live', { exact: true })).toBeVisible();
      }
    },
  },
];
