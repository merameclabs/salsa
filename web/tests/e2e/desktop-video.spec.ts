import { expect, test } from '@playwright/test';

import { copiedJoinLink, hookOf } from './app-helpers.ts';
import {
  clickXterm,
  devStats,
  desktopRgb,
  desktopStats,
  egressShown,
  openDesktop,
  pixelsEqualXwd,
  psnrAtLeast,
} from './desktop-app-helpers.ts';
import { type Desktop, desktopFor, env, fileHolds, x11 } from './desktop-helpers.ts';

// Desktops over V: the gateway encodes the desktop as AV1, and the page decodes it with
// WebCodecs. V is lossy, so pictures are compared with the X server's by their luma PSNR,
// not pixel for pixel; `?egress=rects` keeps the lossless stream. A vnc open
// asks for passthrough in desktop mode, and the loopback is a LAN, where the gateway moves it to
// passthrough a moment in (desktop-tight-jpeg.spec.ts): the tests here of an opener's V ask for it
// with `?egress=v`. Each test has its own testenv and target, as desktop.spec.ts's. In the app:
// the old status bar's `egress: NAME` is the session details' Egress.

test.use({ viewport: { width: 1400, height: 1300 } });

/** Legible: the luma PSNR the V tests ask of the canvas against xwd. */
const PSNR_DB = 40;

let desktop: Desktop | undefined;

test.afterEach(async () => {
  await desktop?.done();
  desktop = undefined;
});

test('a vnc desktop opens over V, shows egress: v, and takes typing', async ({ page }) => {
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  const v = desktop.vnc;
  await openDesktop(page, desktop.target, 'v');
  await egressShown(page, 'v');
  const stats = await desktopStats(page);
  expect(stats.egress).toBe('v');
  expect(stats.surface).toEqual([1024, 768]);
  expect(stats.video?.codec).toMatch(/^av01\.0\.\d{2}M\.08$/);
  expect(stats.video?.keyframes).toBeGreaterThanOrEqual(1);
  expect([stats.video?.width, stats.video?.height, stats.video?.pictureWidth, stats.video?.pictureHeight]).toEqual([
    1024, 768, 1024, 768,
  ]);
  await psnrAtLeast(page, v, PSNR_DB);
  await clickXterm(page);
  await page.keyboard.type('echo typed-over-v > v.txt');
  await page.keyboard.press('Enter');
  await fileHolds(v, 'v.txt', 'typed-over-v');
});

test("the page tells the server each access unit's arrival, which paces the native rung", async ({ page }) => {
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  await openDesktop(page, desktop.target, 'v');
  await egressShown(page, 'v');
  // Typing makes access units; each one's VideoReceived reaches the native rung's rate control,
  // whose delays and least round trip the dev stats show.
  await clickXterm(page);
  await page.keyboard.type('echo paced');
  const rate = async () => (await devStats(page))['video']['rungs']['native']['rate'] as Record<string, any> | null;
  await expect.poll(async () => (await rate())?.['queue_ms']?.['n'] ?? 0).toBeGreaterThan(0);
  const r = await rate();
  expect(r?.['min_trip_ms']).toEqual(expect.any(Number));
  expect(r?.['target_bps']).toBeGreaterThanOrEqual(150_000);
});

test('with ?egress=rects the desktop stays lossless', async ({ page }) => {
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  await openDesktop(page, desktop.target, 'rects');
  await egressShown(page, 'rects');
  const stats = await desktopStats(page);
  expect(stats.egress).toBe('rects');
  expect(stats.video).toBeNull();
  await pixelsEqualXwd(page, desktop.vnc);
});

test('a viewer who joins over V starts from a key frame', async ({ page, browser }) => {
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  const v = desktop.vnc;
  await openDesktop(page, desktop.target);
  const link = await copiedJoinLink(page);
  const context = await browser.newContext({ ignoreHTTPSErrors: true });
  const viewer = await context.newPage();
  try {
    await viewer.goto(link);
    await expect(viewer.getByTestId('app-session-status')).toHaveText('Open');
    expect((await hookOf(viewer).state())?.role).toBe('viewer');
    await egressShown(viewer, 'v', 5000);
    await expect
      .poll(async () => (await desktopStats(viewer)).video?.keyframes ?? 0, { timeout: 5000 })
      .toBeGreaterThanOrEqual(1);
    await psnrAtLeast(viewer, v, PSNR_DB);
  } finally {
    await context.close();
  }
});

test('a dropped connection resumes over V from a key frame', async ({ page }) => {
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  const v = desktop.vnc;
  await openDesktop(page, desktop.target, 'v');
  const before = (await desktopStats(page)).video?.keyframes ?? 0;
  expect(before).toBeGreaterThanOrEqual(1);
  await hookOf(page).dropConnection();
  await expect(page.getByTestId('app-session-status')).toHaveText('Open', { timeout: 10_000 });
  await expect
    .poll(async () => (await desktopStats(page)).video?.keyframes ?? 0, { timeout: 10_000 })
    .toBeGreaterThan(before);
  await egressShown(page, 'v');
  await psnrAtLeast(page, v, PSNR_DB);
  await clickXterm(page);
  await page.keyboard.type('echo resumed-over-v > resumed.txt');
  await page.keyboard.press('Enter');
  await fileHolds(v, 'resumed.txt', 'resumed-over-v');
});

test("the V stream follows the server's resize", async ({ page }) => {
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  const v = desktop.vnc;
  await openDesktop(page, desktop.target, 'v');
  // xrandr may print a BadValue error and still resize: the size is what counts.
  x11(v, 'xrandr', ['--fb', '800x600'], true);
  await expect.poll(async () => (await desktopStats(page)).surface, { timeout: 5000 }).toEqual([800, 600]);
  await expect.poll(async () => (await desktopStats(page)).video?.width, { timeout: 5000 }).toBe(800);
  await psnrAtLeast(page, v, PSNR_DB);
  x11(v, 'xrandr', ['--fb', '1024x768'], true);
  await expect.poll(async () => (await desktopStats(page)).surface, { timeout: 5000 }).toEqual([1024, 768]);
  await expect.poll(async () => (await desktopStats(page)).video?.width, { timeout: 5000 }).toBe(1024);
  await psnrAtLeast(page, v, PSNR_DB);
});

test('a still screen comes exact over V, and again after it changes', async ({ page }) => {
  // The video's picture of a still screen isn't the screen (its colour is at half the
  // resolution): once it is settled the gateway sends the screen's own pixels over it (`Exact`),
  // and the page draws each frame's coded parts alone, so they stay. Coloured text is the case.
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  const v = desktop.vnc;
  await openDesktop(page, desktop.target, 'v');
  await egressShown(page, 'v');
  await clickXterm(page);
  await page.keyboard.type("printf '\\033[31mred \\033[34mblue \\033[35mmagenta \\033[32mgreen\\033[0m\\n'");
  await page.keyboard.press('Enter');
  await pixelsEqualXwd(page, v, 15_000);
  expect((await desktopStats(page)).egress).toBe('v');
  // New text: what the video coded again comes exact again.
  await page.keyboard.type('echo exact again');
  await page.keyboard.press('Enter');
  await pixelsEqualXwd(page, v, 15_000);
});

test("a browser without the gateway's video codec in WebCodecs falls back to rects", async ({ page }) => {
  // The page's probe runs on the main thread: this browser now says it can't decode any codec
  // (AV1, which the gateway makes, among them).
  await page.addInitScript(() => {
    VideoDecoder.isConfigSupported = () => Promise.resolve({ supported: false } as VideoDecoderSupport);
  });
  // Asked for V, as a page outside desktop mode asks by default (in it, a vnc open asks for
  // passthrough, which needs no video codec).
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  await openDesktop(page, desktop.target, 'v');
  await egressShown(page, 'rects');
  expect((await desktopStats(page)).video).toBeNull();
  await pixelsEqualXwd(page, desktop.vnc);
});

test('a desktop larger than H.264 allows is scaled to fit', async ({ page }) => {
  desktop = await desktopFor(env('SALSA_E2E_STATE'), ['--size', '4096x2160']);
  await openDesktop(page, desktop.target, 'v');
  const stats = await desktopStats(page);
  expect(stats.surface).toEqual([4096, 2160]);
  expect(stats.video?.pictureWidth).toBe(2048);
  expect(stats.video?.pictureHeight).toBe(1080);
  expect([stats.video?.width, stats.video?.height]).toEqual([4096, 2160]);
  expect(stats.frames).toBeGreaterThan(0);
  const rgb = await desktopRgb(page);
  expect([rgb?.width, rgb?.height]).toEqual([4096, 2160]);
});
