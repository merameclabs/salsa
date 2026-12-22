import { type Browser, type BrowserContext, type LaunchOptions, type Page, expect, test, webkit } from '@playwright/test';

import { appUrl, hookOf } from './app-helpers.ts';
import { clickXterm, desktopStats, openDesktop } from './desktop-app-helpers.ts';
import { type Desktop, desktopFor, env, fileHolds, rdpDesktopFor, typeKeys } from './desktop-helpers.ts';

// Desktops in WebKit, Safari's engine: on an iPad and
// on a Mac, Safari 26.6 opened SSH but no VNC or RDP desktop, which stayed black at "Not
// connected" with no launch on the server. The desktop's view asked a ResizeObserver for the
// `device-pixel-content-box`, which WebKit doesn't have: `observe` threw a TypeError in the
// session's constructor, before its open.
//
// This suite launches its own WebKit (Playwright's, from the dev shell's browsers), as
// desktop-hidpi.spec.ts launches its own Chromium. Playwright's WebKit on Linux has neither
// WebTransport nor an H.264 decoder, nor WebGL2 in a worker, where Safari has all three: so its
// vnc desktop comes as rects over WSS, and an rdp desktop (which takes no rects) can open but not
// be drawn here. What it shows is that a desktop opens in WebKit at all, and takes the keyboard.

let browser: Browser;
let context: BrowserContext;
let page: Page;
let desktop: Desktop | undefined;
let errors: string[] = [];

test.beforeAll(async () => {
  // Not the project's launch options, which are Chromium's (its switches, SALSA_CHROMIUM's path):
  // the runner merges them into this launch, and an undefined path takes its place.
  browser = await webkit.launch({ args: [], executablePath: undefined } as unknown as LaunchOptions);
});

test.afterAll(async () => {
  await browser?.close();
});

test.beforeEach(async () => {
  context = await browser.newContext({ ignoreHTTPSErrors: true, viewport: { width: 1280, height: 800 } });
  page = await context.newPage();
  errors = [];
  page.on('pageerror', (e) => errors.push(`${e.name}: ${e.message}`));
});

test.afterEach(async () => {
  await context?.close();
  await desktop?.done();
  desktop = undefined;
});

test('in WebKit a vnc desktop opens, is drawn and takes typing @app', async () => {
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  await openDesktop(page, desktop.target);
  expect((await desktopStats(page)).egress).toBe('rects');
  await clickXterm(page);
  await typeKeys(page, 'echo Typed-In_WebKit:7 > w.txt');
  await page.keyboard.press('Enter');
  await fileHolds(desktop.vnc, 'w.txt', 'Typed-In_WebKit:7', 5000);
  expect(errors).toEqual([]);
});

test('in WebKit an rdp desktop opens: its launch and ticket are asked for, and the session is open @app', async () => {
  desktop = await rdpDesktopFor(env('SALSA_E2E_STATE'));
  const launch = page.waitForRequest((r) => r.method() === 'POST' && r.url().endsWith('/api/v1/launches'));
  // Passthrough: the one egress an rdp desktop takes that this WebKit can ask for (rects are
  // refused, and V needs a decoder it lacks). It isn't drawn here, without WebGL2 in a worker.
  await page.goto(appUrl(`targets/${encodeURIComponent(desktop.target)}?egress=passthrough`));
  await launch;
  await expect.poll(async () => (await hookOf(page).state())?.status, { timeout: 15_000 }).toBe('open');
  expect((await hookOf(page).state())?.role).toBe('controller');
  expect(errors).toEqual([]);
});
