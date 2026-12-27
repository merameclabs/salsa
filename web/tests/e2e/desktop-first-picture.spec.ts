import { type Page, expect, test } from '@playwright/test';

import { appUrl } from './app-helpers.ts';
import { closeSession, desktopDrawn, desktopElement, desktopStats, psnrAtLeast } from './desktop-app-helpers.ts';
import { type Desktop, desktopFor, env } from './desktop-helpers.ts';

// A vnc desktop's first picture, opened from home on a LAN (the loopback is one): the gateway
// sends the first frame as the target sent it, a `Screen`, ahead of its stream's key frame, and
// the page draws it with its WASM codecs; and the canvas takes the size the desktop had last
// time as the open begins, before the session has said anything
// (docs/design/display-and-media.md §7.3).

test.use({ viewport: { width: 1400, height: 1300 } });

let desktop: Desktop | undefined;

test.afterEach(async () => {
  await desktop?.done();
  desktop = undefined;
});

/** Home, searched for `name`, once the page has prepared for a desktop while idle: its workers
 * and the codecs' WebAssembly are there before the open. */
async function homePrepared(page: Page, name: string): Promise<void> {
  const fetched = new Set<string>();
  page.on('requestfinished', (request) => fetched.add(new URL(request.url()).pathname.split('/').pop() ?? ''));
  await page.goto(appUrl(`?q=${encodeURIComponent(name)}`));
  await expect(page.getByTestId(`salsa-target-${name}`)).toContainText('VNC');
  await expect
    .poll(() => ['net-worker.js', 'display-worker.js', 'salsa_codecs_bg.wasm'].every((file) => fetched.has(file)), { timeout: 10_000 })
    .toBe(true);
}

/** The 2D canvas's own size (its bitmap's, as the page's thread knows it) and whether its CSS
 * box is set. */
async function canvasSize(page: Page): Promise<[number, number, boolean]> {
  return desktopElement(page)
    .getByTestId('desktop-canvas')
    .evaluate((c) => {
      const canvas = c as HTMLCanvasElement;
      return [canvas.width, canvas.height, canvas.style.width !== '' && canvas.style.height !== ''] as [number, number, boolean];
    });
}

test('a vnc desktop opened from home shows its first picture as the target sent it, on a canvas of the size it had last time', async ({ page }) => {
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  const name = desktop.target;
  await homePrepared(page, name);
  await page.getByTestId(`salsa-target-${name}`).click();
  await desktopDrawn(page);
  // The first frame came as it was, once, and the stream's key frame after it: the picture is
  // the stream's from there.
  const stats = await desktopStats(page);
  expect(stats.screens).toBe(1);
  expect(stats.egress).toBe('v');
  expect(stats.surface).toEqual([1024, 768]);
  expect(stats.video?.keyframes).toBeGreaterThanOrEqual(1);
  await psnrAtLeast(page, desktop.vnc, 40);
  // The page remembers the desktop's size by its target.
  const kept = await page.evaluate(() => JSON.parse(localStorage.getItem('salsa.surfaces') ?? '{}') as Record<string, [number, number]>);
  expect(kept[name]).toEqual([1024, 768]);

  // Opened again, its ticket held back: nothing of the session has come, and the canvas has the
  // remembered size already, in the page's own layout too.
  await closeSession(page);
  let release = () => {};
  const held = new Promise<void>((resolve) => (release = resolve));
  await page.route('**/api/v1/launches', async (route) => {
    await held;
    await route.continue();
  });
  await page.getByTestId(`salsa-target-${name}`).click();
  await expect(page.getByTestId('app-session-desktop')).toHaveAttribute('protocol', 'vnc');
  await expect.poll(() => canvasSize(page), { timeout: 10_000 }).toEqual([1024, 768, true]);
  await expect(page.getByTestId('app-session-status')).not.toHaveText('Open');
  release();
  await desktopDrawn(page);
  expect((await desktopStats(page)).screens).toBe(1);
  await psnrAtLeast(page, desktop.vnc, 40);
});
