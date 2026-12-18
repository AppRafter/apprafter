// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The D.5 read-screen cases (WI-684 origins; Root530 B78/B80/B81/B82), COLLECTED since
// WI-816: `e2e/d5-read-screens.spec.ts` runs every case here against the real app — the
// actual Shell under the actual LockGate over the genuine browser mock — through the real
// driver (`e2e/d5-read-screens.driver.ts`) behind the mock boundary. Nothing here is
// dormant any more; the registration below is what the spec calls. Evidence stays honest
// and layered: a browser case proves the page and the wire it drove, never the native GUI
// or a Rust restart; an unknown-id settle here is the mock boundary's inertness — the
// wire's signal-before-start guarantee is unit-tested in the state layer, not re-provable
// from the page. Held reads are the harness's determinism, not a product mode: the mock
// keeps the named kinds until the driver settles them, with genuine generated pack answers
// routed per target (`__mockD5.setCases` — never rebuilt, never relabelled). Interaction
// copy is the screens' actual accessible text ('Overview', 'Nodes', 'Platform', 'Live',
// 'Refresh', 'Node inspection', 'Refresh inspection'), never CLI command names. Generic
// section moves go through the real Shell sidebar's own items (WI-973) — the read frame
// renders no section picker of its own — and the Overview node drill keeps choosing exactly
// the named node.
import type { Page } from '@playwright/test';

/** The generated Core pack's own id unions: closed keys, so a typo is a compile error. */
type H1Pack = typeof import('../../src/ipc/generated/fixtures/h1-screens').H1_SCREEN_FIXTURES;
/** Playwright's `expect` as the future spec passes it in — this file imports no runtime. */
type Expect = typeof import('@playwright/test').expect;

type StatusFixtureId = keyof H1Pack['status'];
/** The h1 pack's ids plus WI-966's one narrow drilldown id, from the generated matrix pack. */
type TopFixtureId = keyof H1Pack['top'] | 'top-multi-node-second-unmeasured';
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
  /** The read ids in flight right now (held or answering), sorted, as strings. */
  pending(): Promise<readonly string[]>;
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

/** The inspection card's own Refresh: scoped to the card's section, away from the header. */
function inspectionRefreshOf(page: Page) {
  return page
    .getByRole('heading', { name: 'Node inspection', exact: true })
    .locator('xpath=ancestor::section[1]')
    .getByRole('button', { name: 'Refresh', exact: true });
}

/**
 * The Shell sidebar's own section item — the real app's only generic section navigation
 * (WI-973). Each name is unique among the page's buttons, so the role query stays exact.
 */
function sectionItem(page: Page, name: 'Overview' | 'Nodes' | 'Platform') {
  return page.getByRole('button', { name, exact: true });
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
      await expect(sectionItem(page, 'Overview')).toHaveAttribute('aria-current', 'page');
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
      await sectionItem(page, 'Nodes').click();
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
      await sectionItem(page, 'Platform').click();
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
      // The accepted screens render an unmeasured read as the em dash, never a fabricated 0
      // (OverviewScreen: 'capacity … · in use —'); the case's requirement is that absence,
      // and no "0 of" summary may appear either.
      await expect(page.getByText(/in use —/).first()).toBeVisible();
      await expect(page.getByText(/^0 of\b/)).toHaveCount(0);
    },
  },
  {
    id: 'b81-shared-top-one-owner-across-pages',
    bRef: 'B81',
    section: 'overview',
    title: 'section cycles keep the one shared Top; a returned-to Overview resumes Status',
    fixtures: { status: 'status-healthy', top: 'top-measured-with-other' },
    async run({ page, expect, driver }) {
      await sectionItem(page, 'Nodes').click();
      await sectionItem(page, 'Overview').click();
      await sectionItem(page, 'Nodes').click();
      const reads = await driver.trace();
      // Returning to Overview RE-ENABLES the status read, and the accepted foundation asks
      // again at once (state/readTab: the re-enabled ask) — after one return: two status
      // reads. The shared Top stays the ONE read across every section.
      expect(reads.filter((entry) => entry.kind === 'status').length).toBe(2);
      expect(reads.filter((entry) => entry.kind === 'top').length).toBe(1);
      expect(reads.filter((entry) => entry.kind === 'platform').length).toBe(0);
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
      // The accepted contract (state/readTab: the manual refresh honours the tab/window/
      // scope gate, not the switch): the header Refresh stays enabled and works — the
      // section's own Status + Top, and never a node operation.
      const refresh = page.getByRole('button', { name: 'Refresh', exact: true });
      await expect(refresh).toBeEnabled();
      const startedOf = async (kind: 'status' | 'top') =>
        (await driver.trace()).filter((entry) => entry.kind === kind).length;
      const statusBefore = await startedOf('status');
      const topBefore = await startedOf('top');
      await refresh.click();
      await expect.poll(async () => startedOf('status')).toBe(statusBefore + 1);
      await expect.poll(async () => startedOf('top')).toBe(topBefore + 1);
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
      // The mount's reads settled and rendered: the cache the hide must keep is real.
      await expect(page.getByRole('heading', { name: 'Health', exact: true })).toBeVisible();
      await page.getByRole('button', { name: 'Refresh', exact: true }).click();
      // Both held refresh reads are observable, and their ids are exact, not a bound.
      await expect.poll(async () => (await driver.pending()).length).toBe(2);
      const pending = await driver.pending();
      await driver.setWindowVisible(false);
      const cancels = (await driver.trace()).filter((entry) => entry.kind === 'read-cancel');
      // The hide cancels EACH pending ReadId exactly once, and no other id.
      expect(cancels.map((entry) => entry.id).sort()).toEqual(pending);
      expect(new Set(cancels.map((entry) => entry.id)).size).toBe(cancels.length);
      // The cache is kept: the mount's settled facts still show, hidden or not.
      await expect(page.getByRole('heading', { name: 'Health', exact: true })).toBeVisible();
    },
  },
  {
    id: 'minimized-paused-policy',
    section: 'overview',
    title: 'a hidden window shows Paused while minimized remains unknown',
    fixtures: { status: 'status-healthy' },
    driverRequirements: ['native hidden-window visibility with minimized unknown'],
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
      await sectionItem(page, 'Nodes').click();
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
      await sectionItem(page, 'Nodes').click();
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
      await sectionItem(page, 'Nodes').click();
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
      await sectionItem(page, 'Nodes').click();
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
    title:
      'held refresh reads cancel by exact id on tab-hide; a late settle while hidden starts nothing',
    fixtures: { status: 'status-healthy', top: 'top-measured-with-other' },
    driverRequirements: ['tab-hide cancels the pending read along the real abort path'],
    async run({ page, expect, driver }) {
      // The mount's reads settled and rendered before anything else moves.
      await expect(page.getByRole('heading', { name: 'Health', exact: true })).toBeVisible();
      const startedOf = async (kind: 'status' | 'top' | 'read-cancel') =>
        (await driver.trace()).filter((entry) => entry.kind === kind).length;
      // Abort BEFORE start: an unknown id's settle is inert at the mock boundary — the
      // wire's signal-before-start guarantee is unit-tested in the state layer, not
      // re-provable from the page.
      const before = (await driver.trace()).length;
      await driver.completePending('no-such-pending-id', { kind: 'cancel' });
      expect((await driver.trace()).length).toBe(before);
      // Phase, the manual refresh: both its reads are held, and their ids are exact.
      await page.getByRole('button', { name: 'Refresh', exact: true }).click();
      const statusAfterRefresh = await startedOf('status');
      const topAfterRefresh = await startedOf('top');
      await expect.poll(async () => (await driver.pending()).length).toBe(2);
      const pending = await driver.pending();
      const reads = (await driver.trace()).filter(
        (entry) => entry.kind === 'status' || entry.kind === 'top',
      );
      const read = reads[reads.length - 1];
      if (read === undefined) throw new Error('the started live read is missing');
      expect(pending).toContain(read.id);
      // Phase, cancellation: the tab hides along the real abort path — each pending ReadId
      // cancels exactly once, and no other id.
      await driver.setTabActive(false);
      await expect.poll(async () => startedOf('read-cancel')).toBe(2);
      const cancels = (await driver.trace()).filter((entry) => entry.kind === 'read-cancel');
      expect(cancels.map((entry) => entry.id).sort()).toEqual(pending);
      // Phase, a late settle while hidden: no fresh read, and the cache still shows.
      for (const id of pending) await driver.completePending(id, { kind: 'value' });
      expect(await startedOf('status')).toBe(statusAfterRefresh);
      expect(await startedOf('top')).toBe(topAfterRefresh);
      expect(await driver.pending()).toEqual([]);
      // Phase, reshow: the shown tab's re-enabled reads fetch again — and
      // because the page holds them, TanStack's re-enable supersede (cancelRefetch against
      // the still-held ask) makes TWO starts per kind, of which the replacement stays
      // pending: exactly two new Status ids, exactly two new Top ids, and the catch-up's
      // replacements are the only reads in flight.
      await driver.setTabActive(true);
      await expect.poll(async () => startedOf('status')).toBe(statusAfterRefresh + 2);
      await expect.poll(async () => startedOf('top')).toBe(topAfterRefresh + 2);
      expect((await driver.pending()).length).toBe(2);
      await expect(page.getByRole('heading', { name: 'Health', exact: true })).toBeVisible();
    },
  },
  {
    id: 'scope-close-retired-handlers-inert',
    section: 'nodes',
    title: 'after the scope closes, retired handlers and a late id start nothing',
    fixtures: { top: 'top-measured-with-other', node: 'node-active-full' },
    async run({ page, expect, driver }) {
      await sectionItem(page, 'Nodes').click();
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
      await sectionItem(page, 'Nodes').click();
      await driver.completePending(await firstNodeAsk(driver), { kind: 'value' });
      await driver.lock();
      await expect(page.getByRole('heading', { name: 'Machine', exact: true })).toBeHidden();
      await driver.mount();
      await driver.setWindowVisible(true);
      await sectionItem(page, 'Nodes').click();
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
      // The closed owner is gone; the Shell's own next-tab rule shows the paused neighbour,
      // and the sidebar's generic Platform move starts nothing there (Live stays paused).
      await sectionItem(page, 'Platform').click();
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
        await expect(page.getByText('Live', { exact: true })).toBeVisible();
        // The header's one control set (the Live switch, the state line, the Refresh) stays
        // inside the layout; the generic section picker is gone (WI-973), the sidebar's
        // own items carry the routes.
        const box = await page.locator('.read-tab-preview-controls').boundingBox();
        if (box === null) throw new Error('the header controls have no box');
        expect(box.x + box.width).toBeLessThanOrEqual(width);
      }
    },
  },
  {
    id: 'drilldown-named-node-then-platform',
    section: 'overview',
    title:
      'the Overview drilldown: the waiting approvals banner, the second node in Nodes, the sidebar to Platform',
    fixtures: {
      status: 'status-approvals-pending',
      top: 'top-multi-node-second-unmeasured',
      platform: 'platform-stack',
    },
    async run({ page, expect }) {
      // The read's own approvals lead the page: Core's waiting plans, raw, before every
      // summary card — genuine generated answers (`h1-screens`' approvals fixture) routed by
      // the mock's narrow drilldown exposure (WI-966).
      await expect(page.getByText('2 plans are waiting for a decision')).toBeVisible();
      await expect(page.getByText('shop/docs-migration')).toBeVisible();
      await expect(page.getByText('shop/keys-rotation')).toBeVisible();
      // The Nodes table's node-name action: the same controlled tab moves to the Nodes
      // section with exactly that node chosen — here the read's SECOND node, chosen by its
      // own name (`d5-matrix`'s multi-node top) — and the shown Nodes page's own guarded ask
      // stays the only node start.
      await page.getByRole('button', { name: 'solo-2' }).click();
      await expect(page.getByRole('heading', { level: 1, name: 'Nodes' })).toBeVisible();
      await expect(page.getByRole('radio', { name: 'solo-2' })).toBeChecked();
      await expect(sectionItem(page, 'Nodes')).toHaveAttribute('aria-current', 'page');
      // Every generic section move is the Shell sidebar's alone (WI-973): Overview again,
      // then Platform through its own item — no Platform detail action on the read frame.
      await sectionItem(page, 'Overview').click();
      await expect(page.getByRole('heading', { level: 1, name: 'Overview' })).toBeVisible();
      await expect(page.getByRole('button', { name: 'Platform details' })).toHaveCount(0);
      await sectionItem(page, 'Platform').click();
      await expect(page.getByRole('heading', { name: 'Version', exact: true })).toBeVisible();
      await expect(sectionItem(page, 'Platform')).toHaveAttribute('aria-current', 'page');
    },
  },
  {
    id: 'manual-refresh-then-aged-last-read',
    section: 'overview',
    title: 'the manual refresh re-reads the section; the header ages the last successful read',
    fixtures: { status: 'status-healthy', top: 'top-measured-with-other' },
    async run({ page, expect, driver }) {
      await expect(page.getByRole('heading', { name: 'Health', exact: true })).toBeVisible();
      const startedOf = async (kind: 'status' | 'top') =>
        (await driver.trace()).filter((entry) => entry.kind === kind).length;
      const statusBefore = await startedOf('status');
      const topBefore = await startedOf('top');
      await page.getByRole('button', { name: 'Refresh', exact: true }).click();
      await expect.poll(async () => startedOf('status')).toBe(statusBefore + 1);
      await expect.poll(async () => startedOf('top')).toBe(topBefore + 1);
      // While Live polls, the state line carries the last successful read's own age.
      await expect(page.getByText(/last read \d+ \w+ ago/)).toBeVisible();
      // Live off: no polling claim survives — the aged last read alone stays the truth.
      await page.getByRole('switch').click();
      await expect(page.getByText(/^Last read \d+ \w+ ago$/)).toBeVisible();
      await expect(page.getByText(/Polling/)).toHaveCount(0);
    },
  },
  {
    id: 'held-refresh-refusal-recovers',
    section: 'overview',
    title: 'a refused manual refresh reads as a failed access state; a fresh refresh recovers',
    fixtures: { status: 'status-healthy', top: 'top-measured-with-other' },
    driverRequirements: ['the harness holds status and top so the case settles its own reads'],
    async run({ page, expect, driver }) {
      // The mount's reads settled and rendered: there is a cache to keep through the failure.
      await expect(page.getByRole('heading', { name: 'Health', exact: true })).toBeVisible();
      await page.getByRole('button', { name: 'Refresh', exact: true }).click();
      await expect.poll(async () => (await driver.pending()).length).toBe(2);
      // The reads refuse — this boundary's honest offline answer, and the age keeps its
      // retention: a failed read is never presented as fresh.
      for (const id of await driver.pending()) {
        await driver.completePending(id, { kind: 'refusal', reason: 'cluster unreachable' });
      }
      await expect(page.getByRole('heading', { name: 'Health', exact: true })).toBeHidden();
      await expect(page.getByText(/Couldn’t read prod-eu/).first()).toBeVisible();
      await expect(page.getByText('cluster unreachable').first()).toBeVisible();
      await expect(page.getByText(/last read \d+ \w+ ago/)).toBeVisible();
      // Recovery: the manual refresh asks again, the genuine answer lands, the facts return.
      const refresh = page.getByRole('button', { name: 'Refresh', exact: true });
      await expect(refresh).toBeEnabled();
      await refresh.click();
      await expect.poll(async () => (await driver.pending()).length).toBe(2);
      for (const id of await driver.pending()) {
        await driver.completePending(id, { kind: 'value' });
      }
      await expect(page.getByRole('heading', { name: 'Health', exact: true })).toBeVisible();
      await expect(page.getByText(/Couldn’t read prod-eu/)).toHaveCount(0);
    },
  },
];
