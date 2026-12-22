import { defineConfig, devices } from '@playwright/test';

// The vision demo's walk: one test, run once by `32.demo.walk`'s demo.sh against
// tools/demo-env.sh's environment, whose demo.json SALSA_DEMO names. Not part of the e2e
// suite. Its outputDir is its own, never e2e's test-results: Playwright empties a run's outputDir
// when it starts, and e2e may be running beside it.
// Browsers come from the dev shell, as playwright.config.ts says.
const executablePath = process.env['SALSA_CHROMIUM'];
// Chromium resolves `localhost` itself, to ::1 before 127.0.0.1, and WebTransport (QUIC) tries
// only the first: on a machine without an IPv6 loopback (the reference machine) it fails with
// ERR_ADDRESS_INVALID, and where ::1 exists nothing listens there. tools/demo-env.sh's salsa serve
// listens on 127.0.0.1 alone, which is what the system's resolver gives for localhost here, so the
// walk's browser resolves it the same way, as a line in /etc/hosts would. The harness's
// `browser start --resolve localhost=127.0.0.1` does the same for people.
// Its sound goes to Chromium's fake output, not the host's sound server, as playwright.config.ts
// says.
const args = ['--host-resolver-rules=MAP localhost 127.0.0.1', '--disable-audio-output'];

export default defineConfig({
  testDir: './tests/demo',
  forbidOnly: true,
  retries: 0,
  workers: 1,
  timeout: 300_000,
  outputDir: process.env['SALSA_DEMO_OUTPUT'] ?? './test-results-demo',
  reporter: [['list']],
  use: {
    ignoreHTTPSErrors: true,
    trace: 'retain-on-failure',
  },
  projects: [
    {
      name: 'chromium',
      use: {
        ...devices['Desktop Chrome'],
        viewport: { width: 1400, height: 1300 },
        launchOptions: { args, ...(executablePath ? { executablePath } : {}) },
      },
    },
  ],
});
