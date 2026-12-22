// The app is installable: on an iPhone or iPad, Safari offers Web Push only to
// a web app added to the Home Screen, which needs a web app manifest. Chromium's own install check
// (DevTools' `Page.getInstallabilityErrors`) finds nothing wrong with the app's, and its fields are
// the app's: its name, `/app/` its start and scope, standalone, and icons the browser can fetch.
// In Safari on an iPhone outside the Home Screen (no Push, and `navigator.standalone` false),
// Preferences says how to add Salsa there instead of only that it can't notify.
//
// Safari's push itself is a person's check on a real iPhone.

import { expect, test } from '@playwright/test';

import { appUrl } from './app-helpers.ts';

type Manifest = {
  id: string;
  name: string;
  short_name: string;
  start_url: string;
  scope: string;
  display: string;
  icons: { src: string; sizes: string; type: string; purpose?: string }[];
};

test("Chromium's install check accepts the app's manifest, and its icons are served @app", async ({ page }) => {
  await page.goto(appUrl());
  await expect(page.locator('link[rel="manifest"]')).toHaveAttribute('href', '/app/manifest.webmanifest');
  await expect(page.locator('link[rel="apple-touch-icon"]')).toHaveAttribute('href', '/app/icons/apple-touch-icon.png');

  const cdp = await page.context().newCDPSession(page);
  // The browser's own reading of the manifest: no errors, and its fields.
  const read = (await cdp.send('Page.getAppManifest')) as { url: string; errors: { message: string }[]; data?: string };
  expect(read.url).toBe(new URL('/app/manifest.webmanifest', page.url()).href);
  expect(read.errors).toEqual([]);
  const manifest = JSON.parse(read.data ?? '{}') as Manifest;
  expect(manifest).toMatchObject({ id: '/app/', name: 'Salsa', short_name: 'Salsa', start_url: '/app/', scope: '/app/', display: 'standalone' });
  // Its install check: nothing stands in the way (no icon too small, no missing field).
  await expect
    .poll(async () => ((await cdp.send('Page.getInstallabilityErrors')) as { installabilityErrors: { errorId: string }[] }).installabilityErrors.map((e) => e.errorId))
    .toEqual([]);

  // Each icon the manifest and the page name is a PNG of its size.
  const icons = [...manifest.icons.map((i) => ({ src: i.src, sizes: i.sizes })), { src: '/app/icons/apple-touch-icon.png', sizes: '180x180' }];
  expect(manifest.icons.map((i) => `${i.sizes} ${i.purpose ?? 'any'}`)).toEqual(['192x192 any', '512x512 any', '512x512 maskable']);
  for (const icon of icons) {
    const answer = await page.request.get(new URL(icon.src, page.url()).href);
    expect(answer.status(), icon.src).toBe(200);
    expect(answer.headers()['content-type'], icon.src).toBe('image/png');
    const png = await answer.body();
    // A PNG's signature, then its IHDR's width and height.
    expect(png.subarray(1, 4).toString('latin1'), icon.src).toBe('PNG');
    expect(`${png.readUInt32BE(16)}x${png.readUInt32BE(20)}`, icon.src).toBe(icon.sizes);
  }
});

test("in Safari on an iPhone, outside the Home Screen, Preferences says how to add Salsa there @app", async ({ browser }) => {
  // An iPhone's Safari in a tab: no Push or Notification, and `navigator.standalone` false.
  const context = await browser.newContext({
    viewport: { width: 390, height: 844 },
    isMobile: true,
    hasTouch: true,
    userAgent: 'Mozilla/5.0 (iPhone; CPU iPhone OS 18_1 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.1 Mobile/15E148 Safari/604.1',
  });
  try {
    await context.addInitScript(() => {
      Reflect.deleteProperty(window, 'PushManager');
      Reflect.deleteProperty(window, 'Notification');
      Object.defineProperty(Navigator.prototype, 'standalone', { configurable: true, get: () => false });
    });
    const page = await context.newPage();
    await page.goto(appUrl('preferences'));
    const section = page.getByTestId('app-prefs-notify');
    await expect(section.getByTestId('app-notify-standing')).toHaveText(
      'On an iPhone or iPad, Salsa notifies you from its app on your Home Screen. In Safari’s Share menu, choose Add to Home Screen. Open Salsa from there, sign in, and turn notifications on in its Preferences.',
    );
    await expect(section.getByTestId('app-notify-toggle')).toHaveCount(0);

    // The Home Screen app (`standalone` true) on an iOS without Web Push is only unsupported: adding
    // it again wouldn't help.
    await context.addInitScript(() => {
      Object.defineProperty(Navigator.prototype, 'standalone', { configurable: true, get: () => true });
    });
    await page.reload();
    await expect(section.getByTestId('app-notify-standing')).toHaveText('This browser can’t show Salsa’s notifications.');
  } finally {
    await context.close();
  }
});
