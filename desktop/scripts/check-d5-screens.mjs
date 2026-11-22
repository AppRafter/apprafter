// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The one repeatable D.5 screen check (WI-966, WI-975): the existing bun suite, then the
// existing mock-Shell browser specs — `e2e/d5-read-screens.spec.ts` (the read screens and
// their driver cases) and `e2e/d5-layout.spec.ts` (the shell frame's scroll/insets geometry) —
// on the chromium-dark project, the integration gate. No framework: two child processes,
// inherited output, and a non-zero exit the moment a step fails.
//
// Browser prerequisite, declared and fail-closed: the browser step needs a Chromium. Set
// `D5_CHROMIUM_EXECUTABLE` to a local Chromium build (offline sandboxes: no installs, no
// downloads), or have Playwright's own browsers installed and nothing else is needed. When
// neither exists the script names the prerequisite and fails — the bun tests alone are
// never reported as the whole check passing. WebKit is not part of this gate; the webkit
// projects run with `bun run e2e` where Playwright's browsers are installed.

import { spawnSync } from 'node:child_process';
import { existsSync } from 'node:fs';
import { join } from 'node:path';

const desktop = new URL('..', import.meta.url).pathname;
const playwright = join(desktop, 'node_modules', '@playwright', 'test', 'cli.js');

const die = (message) => {
  console.error(`check-d5-screens: ${message}`);
  process.exit(1);
};

/** The declared Chromium path, or `undefined` for Playwright's own installed browser. */
async function findChromium() {
  const declared = process.env.D5_CHROMIUM_EXECUTABLE;
  if (declared !== undefined) {
    if (!existsSync(declared)) die(`D5_CHROMIUM_EXECUTABLE=${declared} does not exist`);
    return declared;
  }
  try {
    const { chromium } = await import(join(desktop, 'node_modules', 'playwright', 'index.mjs'));
    const registryPath = chromium.executablePath();
    if (existsSync(registryPath)) return undefined;
  } catch {
    // No registry build either: the fallthrough below is the honest answer.
  }
  die(
    'no Chromium for the browser gate: set D5_CHROMIUM_EXECUTABLE to a local Chromium build, ' +
      'or install Playwright’s browsers (`npx playwright install chromium`). The bun suite ' +
      'has run, but the check is NOT complete and this exits non-zero.',
  );
}

const run = (name, command, args, env) => {
  console.log(`\n=== ${name}\n$ ${command} ${args.join(' ')}`);
  const result = spawnSync(command, args, { cwd: desktop, stdio: 'inherit', env });
  if (result.status !== 0) {
    die(`"${name}" exited ${result.status} — see its output above`);
  }
};

run('bun suite', 'bun', ['test'], process.env);

const chromiumPath = await findChromium();
const env = { ...process.env };
if (chromiumPath !== undefined) {
  console.log(`check-d5-screens: browser gate on D5_CHROMIUM_EXECUTABLE=${chromiumPath}`);
  env.D5_CHROMIUM_EXECUTABLE = chromiumPath;
}
run(
  'browser gate (mock-Shell D5 specs, chromium-dark)',
  'node',
  [
    playwright,
    'test',
    '-c',
    'e2e/playwright.config.ts',
    // The explicit file set (WI-975): the read-screens spec and the layout spec. Never a
    // broad filter — a testMatch wide enough to catch both would also run standalone proof
    // scripts that this gate does not cover.
    'e2e/d5-read-screens.spec.ts',
    'e2e/d5-layout.spec.ts',
    '--project=chromium-dark',
  ],
  env,
);

console.log('\ncheck-d5-screens: bun suite and browser gate both passed.');
