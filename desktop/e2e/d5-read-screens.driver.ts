// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The real-app driver behind the dormant cases' `D5ReadScreensDriver` (WI-816): the genuine
// app in the browser over `bun run dev:mock`, driven only along real paths — real clicks for
// unlock, targets, tabs, sections and the Live switch; the window's visibility, the fixture
// routing, the held reads and operations, the session trace and the mock lock across the
// mock boundary (`window.__mockD5`) and the real event/IPC wire behind it. No alternative
// app, no testing-only mount, no fake answers: routed fixtures are genuine generated pack
// entries; the driver's per-case page asks only for the hold its scenario documents.
import type { Page } from '@playwright/test';
import type { D5ReadScreenCase, D5ReadScreensDriver } from './dormant/d5-read-screens.cases';

const TARGET = 'prod-eu';
const NEIGHBOUR = 'staging';

/** Calls one `__mockD5` method inside the page: the control object itself cannot cross evaluate. */
const call = <T>(page: Page, method: string, args: readonly unknown[]): Promise<T> =>
  page.evaluate(
    ([method, args]) => {
      const control = (window as unknown as { __mockD5?: Record<string, unknown> }).__mockD5;
      if (control === undefined) throw new Error('the mock IPC harness is not installed');
      const fn = (control as Record<string, (...as: unknown[]) => unknown>)[method];
      if (typeof fn !== 'function') throw new Error(`__mockD5.${method} is missing`);
      return fn(...args) as T;
    },
    [method, args] as [string, readonly unknown[]],
  );

/** Whether the scenario documents a held-read requirement (the hide/tab-hide cancel pair, or
 * a case that settles its own held refresh reads). */
const holdsReads = (scenario: D5ReadScreenCase): boolean =>
  (scenario.driverRequirements ?? []).some((requirement) => /cancel|hold/i.test(requirement));

export async function buildDriver(
  scenario: D5ReadScreenCase,
  page: Page,
): Promise<D5ReadScreensDriver> {
  let closed = false;

  const mount = async (): Promise<void> => {
    if (closed) return;
    // `window=hidden`: the contract oracles below count exact read ids and starts, so the
    // page starts the window hidden — the native pre-reveal state, replayed by window_ready
    // — and mount's explicit show is the one gate-opening event. Without it dev's
    // StrictMode remount would add a start-cancel-restart pair to every mount's trace once
    // the gate opens there, and the ids the cases bind would be remount-dependent.
    const query = holdMode
      ? '?theme=dark&auth=os&opDelayMs=600000&holdReads=status,top&refresh=60&window=hidden'
      : '?theme=dark&auth=os&opDelayMs=600000&window=hidden';
    if (page.url() === 'about:blank') {
      await page.goto(`/${query}`);
      await page.getByRole('heading', { name: 'AppRafter is locked' }).waitFor();
    }
    const locked = await page
      .getByRole('heading', { name: 'AppRafter is locked' })
      .isVisible()
      .catch(() => false);
    if (locked) {
      await page.getByRole('button', { name: 'Unlock' }).click();
      await page.getByRole('heading', { level: 1, name: 'Open a cluster' }).waitFor();
    }
    // Case 17's second mounted scope: a neighbour tab paused at mount, so the shown tab's
    // reads stay alone in the trace and the neighbour starts nothing when it inherits.
    if (
      needsNeighbour &&
      !(await page
        .getByRole('tab', { name: NEIGHBOUR })
        .isVisible()
        .catch(() => false))
    ) {
      await page.getByRole('button', { name: `Open ${NEIGHBOUR}` }).click();
      await page.getByRole('tab', { name: NEIGHBOUR }).click();
      await page.getByRole('heading', { level: 1, name: 'Overview' }).waitFor();
      await page.getByRole('switch').first().click();
      await page.getByRole('switch', { name: 'Paused' }).first().waitFor();
    }
    await call<void>(page, 'setCases', [TARGET, scenario.fixtures]);
    if (
      !(await page
        .getByRole('tab', { name: TARGET })
        .isVisible()
        .catch(() => false))
    ) {
      // The Open buttons live on the Targets view; this is its own navigation path.
      await page
        .getByRole('button', { name: /^Targets/ })
        .first()
        .click();
      await page.getByRole('heading', { level: 1, name: 'Open a cluster' }).waitFor();
      await page.getByRole('button', { name: `Open ${TARGET}` }).click();
    }
    await page.getByRole('heading', { level: 1, name: 'Overview' }).waitFor();
    // The case's explicit show (the `window=hidden` start): the gate opens here, after the
    // mount's effects settled, so the reads the trace binds start on this one real event.
    await call<void>(page, 'setWindowVisible', [true]);
    await page.getByRole('heading', { level: 1, name: 'Overview' }).waitFor();
    // A held read the mount itself started is the harness's to settle: its genuine fixture
    // answer lands, so the case's own held reads are exactly the ones it starts.
    if (holdMode) {
      for (const entry of await call<readonly { kind: string; id: string }[]>(page, 'trace', [])) {
        if (entry.kind === 'status' || entry.kind === 'top') {
          await call<void>(page, 'settle', [entry.id, { kind: 'value' }]);
        }
      }
      await call<void>(page, 'setWindowVisible', [true]);
    }
  };

  const holdMode = holdsReads(scenario);
  const needsNeighbour = (scenario.driverRequirements ?? []).some((requirement) =>
    /second mounted target scope/i.test(requirement),
  );

  return {
    mount,

    setNow: async (ms) => {
      if (closed) return;
      // Date-only fake time: the display clock and ages read it on their own cadence.
      await page.clock.setFixedTime(new Date(ms));
    },

    setWindowVisible: async (visible) => {
      if (closed) return;
      await call<void>(page, 'setWindowVisible', [visible]);
    },

    setTabActive: async (active) => {
      if (closed) return;
      if (!active) {
        // The real path off a shown tab: the Targets view (all tabs' Activities hide).
        await page
          .getByRole('button', { name: /^Targets/ })
          .first()
          .click();
        await page.getByRole('heading', { level: 1, name: 'Open a cluster' }).waitFor();
        return;
      }
      const tab = page.getByRole('tab', { name: TARGET });
      // A closed driver's tab is gone: the call is inert, as the interface requires.
      if (await tab.isVisible().catch(() => false)) {
        await tab.click();
        // The tab keeps its own section: shown-ness is the fact, not a heading name.
        await page.waitForFunction(
          ({ name }) =>
            [...document.querySelectorAll('[role="tab"]')].some(
              (candidate) =>
                candidate.textContent?.includes(name) &&
                candidate.getAttribute('aria-selected') === 'true',
            ),
          { name: TARGET },
        );
      }
    },

    lock: async () => {
      if (closed) return;
      await call<unknown>(page, 'lockNow', []);
      await page.getByRole('heading', { name: 'AppRafter is locked' }).waitFor();
    },

    // Read-only inspection stays available on a closed driver; every control is retired.
    pending: async () => call<readonly string[]>(page, 'pending', []),

    trace: async () => {
      const entries = await call<readonly { kind: string; id: string }[]>(page, 'trace', []);
      return entries.map((entry) => ({
        kind: entry.kind as 'status' | 'top' | 'platform' | 'node-start' | 'read-cancel',
        id: entry.id,
      }));
    },

    completePending: async (id, outcome) => {
      await call<void>(page, 'settle', [id, outcome]);
    },

    close: async () => {
      // The owner scope's real end: the tab's own close. A gone tab is already retired; a
      // neighbour inheriting the view is the Shell's own next-tab rule, not the Targets view.
      closed = true;
      const tab = page.getByRole('tab', { name: TARGET });
      if (await tab.isVisible().catch(() => false)) {
        await page.getByRole('button', { name: `Close ${TARGET}` }).click();
        await tab.waitFor({ state: 'detached' });
      }
    },
  };
}
