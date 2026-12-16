// SPDX-License-Identifier: FSL-1.1-Apache-2.0
// The browser smoke of the shell on the mock IPC (`bun run dev:mock`): Chromium and WebKit, in
// the dark and the light theme, and once with Windows chrome. `bun run e2e` runs it under node:
// Playwright's runner on bun is not reliable. Screenshots go into the report; nothing compares
// them pixel by pixel.
import { defineConfig, devices, type Project } from '@playwright/test';

const PORT = 1420;
const ci = process.env.CI !== undefined;
const desktop = new URL('..', import.meta.url).pathname;
const viewport = { width: 1280, height: 800 };

const BROWSERS = [
  ['chromium', devices['Desktop Chrome']],
  ['webkit', devices['Desktop Safari']],
] as const;
const THEMES = ['dark', 'light'] as const;

// An offline sandbox points D5_CHROMIUM_EXECUTABLE at a local Chromium build — no registry,
// no download; `--no-sandbox` rides with it, as such builds expect. Unset, the projects run
// Playwright's own browsers exactly as before. WebKit has no such override: it only runs
// with Playwright's own installed browsers.
const chromiumPath = process.env.D5_CHROMIUM_EXECUTABLE;
const chromiumOffline =
  chromiumPath !== undefined
    ? { launchOptions: { executablePath: chromiumPath, args: ['--no-sandbox'] } }
    : {};

const projects: Project[] = BROWSERS.flatMap(([browser, device]) =>
  THEMES.map((theme) => ({
    name: `${browser}-${theme}`,
    use: { ...device, viewport, ...(browser === 'chromium' && chromiumOffline) },
    metadata: { query: `?theme=${theme}` },
  })),
);
// The caption buttons render on Windows only.
projects.push({
  name: 'chromium-windows',
  use: { ...devices['Desktop Chrome'], viewport, ...chromiumOffline },
  metadata: { query: '?theme=dark&os=windows' },
});

export default defineConfig({
  testDir: '.',
  outputDir: 'test-results',
  forbidOnly: ci,
  retries: ci ? 1 : 0,
  reporter: [['list'], ['html', { outputFolder: 'playwright-report', open: 'never' }]],
  use: { baseURL: `http://localhost:${PORT}`, trace: 'retain-on-failure' },
  webServer: {
    // An explicit local Node entry over the project-local vite: `bun run dev:mock` resolves
    // `vite` through PATH additions that do not survive Playwright's webServer spawn here
    // ('vite: command not found', exit 127), while this entry starts the same dev server
    // with the mock IPC on.
    command: 'node ./node_modules/vite/bin/vite.js',
    cwd: desktop,
    env: { ...process.env, VITE_MOCK_IPC: '1' },
    port: PORT,
    reuseExistingServer: !ci,
    timeout: 120_000,
  },
  projects,
});
