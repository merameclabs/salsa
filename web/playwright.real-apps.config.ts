import { defineConfig, devices } from '@playwright/test';

// The walk across two real applications with a real model (tests/real-apps/, docs/reports/yardstick.md
// "On other people's applications"): run by hand, never by the suite, as it needs both applications'
// binaries and a model's key. Its server, people and desktop are the test's own.
// Browsers come from the dev shell, as playwright.config.ts says.
const executablePath = process.env['SALSA_CHROMIUM'];

export default defineConfig({
  testDir: './tests/real-apps',
  forbidOnly: true,
  retries: 0,
  workers: 1,
  outputDir: process.env['SALSA_REAL_APPS_OUTPUT'] ?? './test-results-real-apps',
  reporter: [['list']],
  use: {
    actionTimeout: 15_000,
    navigationTimeout: 30_000,
    ignoreHTTPSErrors: true,
    trace: 'off',
  },
  projects: [{ name: 'chromium', use: { ...devices['Desktop Chrome'], launchOptions: { args: ['--disable-audio-output'], ...(executablePath ? { executablePath } : {}) } } }],
});
