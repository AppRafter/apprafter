// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The dormant D.5 read-screen cases, collected (WI-816): every one of the twenty-one runs the
// real app — the actual Shell under the actual LockGate over the genuine browser mock —
// through the real driver behind the mock boundary. Literal results: a case whose oracle
// conflicts with an accepted contract fails here and stays failed; nothing is skipped,
// weakened or dressed up as a pass.
import { expect, test } from '@playwright/test';
import { buildDriver } from './d5-read-screens.driver';
import { registerD5ReadScreenCases } from './dormant/d5-read-screens.cases';

registerD5ReadScreenCases(
  (title, run) => {
    test(title, ({ page }) => run({ page, expect }));
  },
  (scenario, page) => buildDriver(scenario, page),
);

// WI-975: the documented walkthrough with no harness at all — unlock, open the shipped
// target, and the window_ready replay (the native reveal's publish) is the fact the reads'
// gate waits for. Before the mock replayed the snapshot this waited out the reads' pause
// with the Resources card never appearing; it is the no-poke regression proof.
test('a naturally shown window renders the read screens with no harness poke', async ({ page }) => {
  await page.goto('/?theme=dark&auth=os');
  await page.getByRole('button', { name: 'Unlock' }).click();
  await page.getByRole('heading', { level: 1, name: 'Open a cluster' }).waitFor();
  await page.getByRole('button', { name: 'Open prod-eu' }).click();
  await page.getByRole('heading', { level: 1, name: 'Overview' }).waitFor();
  await page.getByRole('heading', { name: 'Health', exact: true }).waitFor({ timeout: 12_000 });
  await expect(page.getByRole('heading', { name: 'Resources', exact: true })).toBeVisible();
  await expect(page.getByRole('heading', { name: 'Nodes', exact: true })).toBeVisible();
});
