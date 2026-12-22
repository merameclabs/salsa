import { readFileSync } from 'node:fs';

import { type Browser, type BrowserContext, type Page, chromium, expect, test } from '@playwright/test';

import { hookOf } from './app-helpers.ts';
import {
  desktopPoint,
  desktopResize,
  desktopRgb,
  desktopStats,
  displayShown,
  openDesktop,
  shownCanvas,
  zoomTo,
} from './desktop-app-helpers.ts';
import {
  type Desktop,
  REAL_DEVICE_SCALE,
  desktopFor,
  env,
  pngRgb,
  pointerAt,
  type Rdp,
  rdpDesktopFor,
  requestFor,
  screenSize,
} from './desktop-helpers.ts';
import type { DesktopResizeView } from './hook-types.ts';

// HiDPI. Playwright's own scale emulation leaves ResizeObserver's
// device-pixel boxes at CSS sizes, so this suite launches its own Chromium with
// --force-device-scale-factor=2 and no viewport emulation (viewport: null): devicePixelRatio is 2
// and device pixels are real. The page asks for its box in device pixels at scale 200, shows the
// desktop one device pixel a pixel, and its cursor as an image-set at 2x.
//
// In the app: the box is the session element's, the canvases are
// in its shadow root, and the old status bar's `display: …` is the element's public `details`.

const DPR = 2;
let browser: Browser;
let context: BrowserContext;
let page: Page;
let desktop: Desktop | undefined;

test.beforeAll(async () => {
  const executablePath = process.env['SALSA_CHROMIUM'];
  browser = await chromium.launch({
    ...(executablePath ? { executablePath } : {}),
    // No host sound device, as playwright.config.ts's browsers.
    args: ['--disable-audio-output', `--force-device-scale-factor=${DPR}`, '--window-size=1280,800'],
  });
});

test.afterAll(async () => {
  await browser.close();
});

test.beforeEach(async () => {
  context = await browser.newContext({ viewport: null, ...REAL_DEVICE_SCALE, ignoreHTTPSErrors: true });
  page = await context.newPage();
});

test.afterEach(async () => {
  await context?.close();
  await desktop?.done();
  desktop = undefined;
});

/** Opens an rdp desktop on `--resize`'s host, and waits until it is the size the page asked for
 * and the canvas shows it one device pixel a pixel: the testenv, the page's view just after the
 * open, and the size. The page knows the new surface at once but sizes the canvas's box only at its
 * first present (desktop.ts), so a point taken between the two maps through the old box. */
async function openResizable(
  egress?: 'v',
): Promise<{ v: Rdp; view: DesktopResizeView; want: [number, number] }> {
  const rdp = await rdpDesktopFor(env('SALSA_E2E_STATE'), ['--resize']);
  desktop = rdp;
  await openDesktop(page, rdp.target, egress);
  const view = await desktopResize(page);
  const want = requestFor(view.box, DPR);
  await expect.poll(async () => (await desktopStats(page)).surface, { timeout: 10_000 }).toEqual(want);
  await expect.poll(async () => (await desktopResize(page)).canvas_device, { timeout: 5000 }).toEqual(want);
  return { v: rdp.vnc, view, want };
}

test('at device pixel ratio 2 an rdp desktop is asked for in device pixels, at scale 200', async () => {
  const { v, view, want } = await openResizable();
  expect(view.dpr).toBe(DPR);
  expect(view.owner).toBe(true);
  expect(await hookOf(page).desktopRequested()).toEqual(want);
  expect(view.open).toEqual({ width: want[0], height: want[1], scale: 200 });
  await expect.poll(() => screenSize(v), { timeout: 10_000 }).toEqual(want);
  await displayShown(page, want[0], want[1], 200);
  const log = readFileSync(v.log_file, 'utf8');
  expect(log).toContain('salsa-disp: client scale 200 device 180');
});

for (const egress of ['v', undefined] as const) {
  test(`at device pixel ratio 2 the canvas shows each desktop pixel on one device pixel${egress === 'v' ? ' (V)' : ' (passthrough)'}`, async () => {
    await openResizable(egress);
    // A screenshot of the canvas's box at device scale is the picture, byte for byte.
    await expect
      .poll(
        async () => {
          const rect = await shownCanvas(page).evaluate((c) => {
            const r = c.getBoundingClientRect();
            return { x: r.x, y: r.y, width: r.width, height: r.height };
          });
          const picture = await desktopRgb(page);
          if (picture === null) return 'no picture';
          // The page at device scale, cut at the canvas's device rectangle: Chrome snaps the canvas
          // to whole device pixels, and a clip in CSS px at a fractional offset would round its
          // own way.
          const full = pngRgb(await page.screenshot({ scale: 'device', animations: 'disabled', caret: 'initial' }));
          const shot = crop(full, Math.round(rect.x * DPR), Math.round(rect.y * DPR), picture.width, picture.height);
          if (Math.round(rect.width * DPR) !== picture.width || Math.round(rect.height * DPR) !== picture.height) {
            return `${rect.width * DPR}x${rect.height * DPR} against ${picture.width}x${picture.height}`;
          }
          return shot.equals(Buffer.from(picture.rgb, 'base64')) ? 'equal' : 'differ';
        },
        { timeout: 10_000, intervals: [200, 500, 1000] },
      )
      .toBe('equal');
  });
}

/** The `width` × `height` RGB pixels of `image` from (`x`, `y`). */
function crop(image: { width: number; height: number; rgb: Buffer }, x: number, y: number, width: number, height: number): Buffer {
  const out = Buffer.alloc(width * height * 3);
  for (let row = 0; row < height; row++) {
    const from = ((y + row) * image.width + x) * 3;
    image.rgb.copy(out, row * width * 3, from, from + width * 3);
  }
  return out;
}

test('at device pixel ratio 2 a click lands on the desktop pixel under it', async () => {
  const { v, want } = await openResizable();
  for (const [x, y] of [
    [101, 51],
    [want[0] - 51, want[1] - 31],
  ] as const) {
    const p = await desktopPoint(page, x, y);
    await page.mouse.move(p.x, p.y);
    await expect.poll(() => pointerAt(v), { timeout: 3000 }).toEqual({ x, y });
  }
});

test('at device pixel ratio 2 the cursor is an image-set at 2x with its hot spot in CSS pixels', async () => {
  await openResizable();
  await expect.poll(async () => (await desktopStats(page)).cursor, { timeout: 10_000 }).not.toBeNull();
  const cursor = (await desktopStats(page)).cursor!;
  const hx = Math.floor(cursor.hot_x / 2);
  const hy = Math.floor(cursor.hot_y / 2);
  await expect
    .poll(() => shownCanvas(page).evaluate((c) => getComputedStyle(c).cursor))
    // The page sets `2x`; Chrome's computed style writes the same resolution as `2dppx`.
    .toMatch(new RegExp(`^image-set\\(url\\("blob:[^"]+"\\) (2x|2dppx)\\) ${hx} ${hy}, default$`));
  // And the inline style the page set is the `2x` form.
  const inline = await shownCanvas(page).evaluate((c) => (c as HTMLElement).style.cursor);
  expect(inline).toMatch(new RegExp(`^image-set\\(url\\("blob:[^"]+"\\) 2x\\) ${hx} ${hy}, default$`));
});

test('a vnc desktop at device pixel ratio 2 keeps one CSS pixel a desktop pixel', async () => {
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  await openDesktop(page, desktop.target);
  await expect.poll(async () => (await desktopStats(page)).cursor, { timeout: 10_000 }).not.toBeNull();
  const surface = (await desktopStats(page)).surface!;
  // At 100%: a desktop larger than its box opens fitted to it, never shown
  // larger than 100%, so never at the device pixels' factor of 2 an owner shows at.
  const box = (await desktopResize(page)).box;
  const fit = Math.max(1, surface[0] / box[0], surface[1] / box[1]);
  await expect.poll(async () => (await desktopResize(page)).shown).toBeCloseTo(fit, 6);
  await zoomTo(page, '100', 1);
  const shown = await shownCanvas(page).evaluate((c) => ({
    width: c.getBoundingClientRect().width,
    cursor: getComputedStyle(c).cursor,
  }));
  expect(shown.width).toBe(surface[0]);
  expect(shown.cursor).not.toContain('image-set');
  // The page owns a vnc desktop's size, and asks for its box in CSS pixels at 100%, never
  // in device pixels: an X desktop doesn't apply a scale. x11vnc refuses it and keeps its size.
  await expect.poll(async () => (await desktopResize(page)).sent.length, { timeout: 3000 }).toBe(1);
  const view = await desktopResize(page);
  expect(view.owner).toBe(true);
  expect(view.k).toBe(1);
  expect(view.sent.map((r) => [r.width, r.height, r.scale])).toEqual([[...requestFor(box, 1), 100]]);
  expect((await desktopStats(page)).surface).toEqual(surface);
});
