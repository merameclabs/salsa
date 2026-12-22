import { defineConfig, devices } from '@playwright/test';

// Browsers come from the dev shell: nixpkgs playwright-driver.browsers through
// PLAYWRIGHT_BROWSERS_PATH, or nixpkgs chromium through SALSA_CHROMIUM as a fallback.
const executablePath = process.env['SALSA_CHROMIUM'];

// The browser's sound goes to Chromium's fake output (`--disable-audio-output`), a stream paced by
// its own real-time clock, as on a machine with no sound card, not to the host's sound server.
// The tests measure the page's sound inside its worklet, before any device, so a device
// adds nothing they check; and when a machine's virtual sound card stops playing,
// a Chromium attached to PipeWire stalls and fails every test with sound in it.
// desktop-hidpi.spec.ts's own browser and playwright.demo.config.ts's take the same switch.
const BROWSER_ARGS = ['--disable-audio-output'];

export default defineConfig({
  testDir: './tests/e2e',
  globalSetup: './tests/e2e/global-setup.ts',
  globalTeardown: './tests/e2e/global-teardown.ts',
  forbidOnly: true,
  retries: 0,
  fullyParallel: true,
  workers: 2,
  timeout: 30_000,
  reporter: [['list']],
  use: {
    // Every click, fill, selectOption, waitFor… and every goto, reload and waitForURL has a
    // deadline. Playwright's default is none: one that waits for what never comes then runs to the
    // test's timeout, whose report names no step (and a cleanup in the test's finally, ended with
    // it, can name the wrong one). With these it fails as `locator.click: Timeout 15000ms
    // exceeded`, with the locator and the line. In a whole run at a load of 17 the slowest act that
    // passed took 4.9 s and the slowest navigation 2.2 s; one that has to wait longer says so with
    // its own `{ timeout }`. A request through `page.request` keeps its own 30 s, and `evaluate` has
    // none. e2e-deadlines.spec.ts holds this.
    actionTimeout: 15_000,
    navigationTimeout: 30_000,
    ignoreHTTPSErrors: true,
    trace: 'retain-on-failure',
  },
  projects: [
    {
      name: 'chromium',
      use: {
        ...devices['Desktop Chrome'],
        launchOptions: { args: BROWSER_ARGS, ...(executablePath ? { executablePath } : {}) },
      },
    },
  ],
});
