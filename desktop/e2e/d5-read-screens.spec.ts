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
