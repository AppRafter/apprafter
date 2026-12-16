// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The Shell's layout geometry (WI-969), measured on the mock Chromium over the real mock IPC
// (the managed `dev:mock` webServer of playwright.config.ts). Only the view's own content
// scrolls: the sidebar and the title bar stay put while the content walks through to its
// last element, with no trailing document overflow — at the default size and at the Rust
// window's own minimum (1024x640, src-tauri/src/window.rs min_inner_size). The D5 read
// screens' named cards keep readable interior insets (the head's 16px inset belongs to the
// whole card: body rows, table boxes, the platform history tail and the node inspection).
// Navigation drives the actual sidebar. No native GUI; a webkit run is skipped, geometry is
// a Chromium measurement.
import { expect, type Page, test } from '@playwright/test';

const TARGET = 'prod-eu';
/** The two window sizes the acceptance names: the Rust minimum and the default. */
const SIZES = [
  { width: 1280, height: 800 },
  { width: 1024, height: 640 },
] as const;

/** Calls one `__mockD5` method inside the page (the control object cannot cross evaluate). */
async function call<T>(page: Page, method: string, args: readonly unknown[]): Promise<T> {
  return page.evaluate(
    async (params: { method: string; args: readonly unknown[] }) => {
      const control = (window as unknown as { __mockD5?: Record<string, unknown> }).__mockD5;
      if (control === undefined) throw new Error('the mock IPC harness is not installed');
      const fn = (control as Record<string, (...as: unknown[]) => unknown>)[params.method];
      if (typeof fn !== 'function') throw new Error(`__mockD5.${params.method} is missing`);
      return (await fn(...params.args)) as T;
    },
    { method, args },
  );
}

test.beforeEach(async ({ browserName }) => {
  test.skip(browserName !== 'chromium', 'the layout geometry is measured on mock Chromium');
});

/** Unlock, route the tall overview fixtures, open the target's tab, show the window. */
async function openOverview(page: Page): Promise<void> {
  await page.goto('/?theme=dark&auth=os&opDelayMs=600000');
  await page.getByRole('button', { name: 'Unlock' }).click();
  await page.getByRole('heading', { level: 1, name: 'Open a cluster' }).waitFor();
  await call<void>(page, 'setCases', [
    TARGET,
    // The browser mock's generated packs (src/ipc/mock/d5-reports): the platform pack's
    // longest history is 2 entries, so no "… and N more" tail can render from a fixture —
    // the History card's own body insets are asserted instead.
    { status: 'status-healthy', top: 'top-measured-with-other', platform: 'platform-stack' },
  ]);
  await page
    .getByRole('button', { name: /^Targets/ })
    .first()
    .click();
  await page.getByRole('button', { name: `Open ${TARGET}` }).click();
  await page.getByRole('heading', { level: 1, name: 'Overview' }).waitFor();
  await call<void>(page, 'setWindowVisible', [true]);
  // The reads settle on their own (no hold): the named cards are the geometry's subject.
  await page.getByRole('heading', { name: 'Health', exact: true }).waitFor();
}

/** The first `.main` in DOM order is the shown tab's own (hidden views are display:none). */
const scrollState = (page: Page) =>
  page.evaluate(() => {
    const main = document.querySelector('.main');
    if (main === null) throw new Error('no main region');
    return {
      docTop: document.scrollingElement?.scrollTop ?? 0,
      docHeight: document.documentElement.scrollHeight,
      docClient: document.documentElement.clientHeight,
      mainTop: main.scrollTop,
      mainMax: main.scrollHeight - main.clientHeight,
    };
  });

const sidebarBox = (page: Page) => page.getByRole('complementary').boundingBox();

test('the shell frame stays put while the content scrolls through to the last card', async ({
  page,
}) => {
  const failures: string[] = [];
  for (const size of SIZES) {
    await page.setViewportSize({ ...size });
    await openOverview(page);

    // The document itself carries no scrollable overflow: the page never over-scrolls.
    const before = await scrollState(page);
    if (before.docHeight !== before.docClient || before.docTop !== 0) {
      failures.push(
        `${size.width}x${size.height}: document ${before.docHeight}px on ${before.docClient}px viewport (top ${before.docTop})`,
      );
    }

    // A real wheel over the content scrolls the content, not the page (the compositor applies
    // the wheel scroll asynchronously, so wait for it before reading).
    await page.mouse.move(size.width - 200, Math.round(size.height / 2));
    await page.mouse.wheel(0, 3000);
    await page
      .waitForFunction(
        () => {
          const main = document.querySelector('.main');
          return main !== null && main.scrollTop > 0;
        },
        undefined,
        { timeout: 2000 },
      )
      .catch(() => {});
    const afterWheel = await scrollState(page);
    if (afterWheel.docTop !== 0) {
      failures.push(`${size.width}x${size.height}: the document scrolled to ${afterWheel.docTop}`);
    }
    if (afterWheel.mainTop <= 0) {
      failures.push(`${size.width}x${size.height}: the content did not scroll on the wheel`);
    }

    // Walking through to the last element: the sidebar stays exactly where it was, the last
    // card is fully inside the view, and the content's own bottom closes the view (no blank
    // trailing page).
    const sidebarBefore = await sidebarBox(page);
    await page.evaluate(() => {
      const main = document.querySelector('.main');
      if (main === null) throw new Error('no main region');
      main.scrollTop = main.scrollHeight;
    });
    const atEnd = await scrollState(page);
    if (Math.abs(atEnd.mainTop - atEnd.mainMax) > 0.5) {
      failures.push(
        `${size.width}x${size.height}: the content stopped at ${atEnd.mainTop} of ${atEnd.mainMax}`,
      );
    }
    const sidebarAfter = await sidebarBox(page);
    if (
      sidebarBefore === null ||
      sidebarAfter === null ||
      sidebarBefore.x !== sidebarAfter.x ||
      sidebarBefore.y !== sidebarAfter.y ||
      sidebarBefore.width !== sidebarAfter.width ||
      sidebarBefore.height !== sidebarAfter.height
    ) {
      failures.push(`${size.width}x${size.height}: the sidebar moved while the content scrolled`);
    }
    const end = await page.evaluate(() => {
      const main = document.querySelector('.main');
      const pageEl = main?.querySelector('.page') ?? null;
      const cards = main ? [...main.querySelectorAll('.card')] : [];
      const last = cards[cards.length - 1];
      if (main === null || pageEl === null || last === undefined) {
        throw new Error('no content to measure');
      }
      const m = main.getBoundingClientRect();
      const p = pageEl.getBoundingClientRect();
      const l = last.getBoundingClientRect();
      const lock = [...document.querySelectorAll('.sidebar .footer-item')]
        .map((el) => el.getBoundingClientRect())
        .find((r) => r.height > 0);
      return {
        main: { top: m.top, bottom: m.bottom },
        pageBottom: p.bottom,
        lastBottom: l.bottom,
        lastTitle: last.querySelector('.card-title')?.textContent ?? '',
        lockBottom: lock?.bottom ?? null,
        viewport: document.documentElement.clientHeight,
      };
    });
    if (Math.abs(end.pageBottom - end.main.bottom) > 1) {
      failures.push(
        `${size.width}x${size.height}: blank trailing page (content bottom ${end.pageBottom} vs view ${end.main.bottom})`,
      );
    }
    if (end.lastBottom > end.main.bottom + 0.5 || end.lastBottom <= end.main.top) {
      failures.push(
        `${size.width}x${size.height}: last card "${end.lastTitle}" not fully visible (bottom ${end.lastBottom}, view ${end.main.top}..${end.main.bottom})`,
      );
    }
    // The sidebar's own footer stays reachable: the Lock item is inside the visible sidebar.
    if (end.lockBottom === null || end.lockBottom > end.viewport + 0.5) {
      failures.push(
        `${size.width}x${size.height}: the sidebar footer is out of reach (bottom ${end.lockBottom} on ${end.viewport}px)`,
      );
    }
  }
  expect(failures, failures.join('\n')).toEqual([]);
});

test('the overview’s named cards keep readable interior insets', async ({ page }) => {
  await openOverview(page);
  const report = await page.evaluate(() => {
    const names = ['Health', 'Approvals', 'Platform', 'Applications', 'Resources', 'Nodes'];
    const out: Record<string, string | null> = {};
    for (const name of names) {
      const card = [...document.querySelectorAll('.card')].find(
        (candidate) => candidate.querySelector('.card-title')?.textContent === name,
      );
      if (card === undefined) {
        out[name] = 'card missing';
        continue;
      }
      const cb = card.getBoundingClientRect();
      const body = card.querySelector('.card-body');
      if (body === null) {
        out[name] = 'no shared card body';
        continue;
      }
      const kids = [...body.children].filter((el) => el.getBoundingClientRect().height > 0);
      if (kids.length === 0) {
        out[name] = 'no measurable body content';
        continue;
      }
      const title = card.querySelector('.card-title');
      const tb = title?.getBoundingClientRect();
      if (tb === undefined) {
        out[name] = 'no card head title';
        continue;
      }
      if (tb.left - cb.left < 12 || tb.right > cb.right - 4) {
        out[name] = `head title not inset (title ${tb.left - cb.left}px from the card edge)`;
        continue;
      }
      for (const kid of kids) {
        const r = kid.getBoundingClientRect();
        if (r.left - cb.left < 12 || cb.right - r.right < 12) {
          out[name] =
            `body content sits on the card's side (${Math.round(r.left - cb.left)}px left inset)`;
          break;
        }
        if (r.bottom > cb.bottom + 0.5) {
          out[name] = 'body content overflows the card bottom edge';
          break;
        }
      }
      if (out[name] !== undefined) continue;
      const lastKid = kids[kids.length - 1];
      if (lastKid === undefined) {
        out[name] = 'no measurable body content';
        continue;
      }
      const last = lastKid.getBoundingClientRect();
      if (cb.bottom - last.bottom < 4) {
        out[name] =
          `no readable inset below the last row (${Math.round(cb.bottom - last.bottom)}px)`;
      } else {
        out[name] = null;
      }
    }
    return out;
  });
  for (const [name, failure] of Object.entries(report)) {
    expect(failure, `${name} card: ${failure ?? 'ok'}`).toBeNull();
  }
});

test('the platform history tail and the node inspection keep the shared insets', async ({
  page,
}) => {
  await openOverview(page);
  // The sidebar is the navigation: the Platform section, then Nodes.
  await page.getByRole('button', { name: 'Platform', exact: true }).click();
  await page.getByRole('heading', { level: 1, name: 'Platform' }).waitFor();
  const history = page
    .locator('.card')
    .filter({ has: page.getByRole('heading', { name: 'History', exact: true }) });
  await expect(history).toBeVisible();
  const historyReport = await history.evaluate((card) => {
    const cb = card.getBoundingClientRect();
    const body = card.querySelector('.card-body');
    if (body === null) return 'no shared card body';
    const kids = [...body.children].filter((el) => el.getBoundingClientRect().height > 0);
    if (kids.length === 0) return 'no measurable body content';
    for (const kid of kids) {
      const r = kid.getBoundingClientRect();
      if (r.left - cb.left < 12 || cb.right - r.right < 12) {
        return `history content sits on the card's side (${Math.round(r.left - cb.left)}px left inset)`;
      }
    }
    const lastKid = kids[kids.length - 1];
    if (lastKid === undefined) return 'no measurable body content';
    const last = lastKid.getBoundingClientRect();
    if (cb.bottom - last.bottom < 4) return 'no readable inset below the history content';
    return null;
  });
  expect(historyReport, `platform history card: ${historyReport ?? 'ok'}`).toBeNull();

  await page.getByRole('button', { name: 'Nodes', exact: true }).click();
  await page.getByRole('heading', { level: 1, name: 'Nodes' }).waitFor();
  const inspection = page
    .locator('.card')
    .filter({ has: page.getByRole('heading', { name: 'Node inspection', exact: true }) });
  await expect(inspection).toBeVisible();
  const inspectionReport = await inspection.evaluate((card) => {
    const cb = card.getBoundingClientRect();
    const body = card.querySelector('.card-body');
    if (body === null) return 'no shared card body';
    const kids = [...body.children].filter((el) => el.getBoundingClientRect().height > 0);
    if (kids.length === 0) return 'no measurable body content';
    for (const kid of kids) {
      const r = kid.getBoundingClientRect();
      if (r.left - cb.left < 12 || cb.right - r.right < 12) {
        return `inspection content sits on the card's side (${Math.round(r.left - cb.left)}px left inset)`;
      }
    }
    const lastKid = kids[kids.length - 1];
    if (lastKid === undefined) return 'no measurable body content';
    const last = lastKid.getBoundingClientRect();
    if (cb.bottom - last.bottom < 4) return 'no readable inset below the inspection content';
    return null;
  });
  expect(inspectionReport, `node inspection: ${inspectionReport ?? 'ok'}`).toBeNull();
});
