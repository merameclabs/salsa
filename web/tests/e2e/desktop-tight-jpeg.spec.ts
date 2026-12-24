import { spawnSync } from 'node:child_process';
import path from 'node:path';

import { expect, test } from '@playwright/test';

import { appUrl, copiedJoinLink, hookOf, playerHook, sessionOpen } from './app-helpers.ts';
import { closeRecorded, desktopStats, devStats, egressShown, openDesktop, psnrAgainstXwd, psnrAtLeast } from './desktop-app-helpers.ts';
import { type Desktop, type Vnc, desktopFor, env, xwdRgbSha256 } from './desktop-helpers.ts';

// Tight's JPEG passed through to a LAN primary (display-and-media.md §6): a person's page opens a
// TigerVNC desktop, which asks for passthrough in desktop mode, and the loopback is a LAN. The
// gateway serves it V, then moves it to passthrough at a forced Epoch and has the adapter ask
// TigerVNC for JPEG: a smooth picture drawn then comes as Tight's JPEG rects, which the page
// decodes as the server made them. A watcher who joins gets V, from the picture `salsa frame`
// decoded from the same JPEGs, and so does the recording's player. JPEG is lossy: the pictures are
// compared with the X server's by their luma PSNR, and the page's isn't xwd's byte for byte.

test.use({ viewport: { width: 1400, height: 1300 } });

/** The luma PSNR asked of a JPEG picture against xwd: Tight's quality level 8. */
const PSNR_DB = 30;

let desktop: Desktop | undefined;

test.afterEach(async () => {
  await desktop?.done();
  desktop = undefined;
});

/** Draws a still, smooth picture (a gradient no palette holds) on the testenv's screen. */
function drawSmooth(v: Vnc): void {
  const script = path.resolve('..', 'checks', 'desktop', 'smooth_x11.py');
  const r = spawnSync('python3', ['-I', script, v.display.replace(/^:/, ''), '600', '400', '320', '240'], { encoding: 'utf8' });
  if (r.status !== 0) throw new Error(`smooth_x11: ${r.stderr}`);
}

test("a LAN page on a TigerVNC desktop gets Tight's JPEG, a watcher and the recording get V's picture", async ({
  page,
  browser,
}) => {
  test.setTimeout(90_000);
  const state = env('SALSA_E2E_STATE');
  desktop = await desktopFor(state, ['--server', 'tigervnc']);
  const v = desktop.vnc;
  // Asked for: a vnc desktop's default is the gateway's video (fewer bytes than Tight's JPEG,
  // and a still screen exact over it).
  await openDesktop(page, desktop.target, 'passthrough');
  // Served V, then passthrough, with JPEG asked for.
  await egressShown(page, 'passthrough', 15_000);
  await expect
    .poll(async () => {
      const s = await devStats(page);
      return { passthrough: s['video']['viewers']['passthrough'], jpeg: s['video']['jpeg'], asked: s['tight']['jpeg_asked'] };
    })
    .toEqual({ passthrough: 1, jpeg: true, asked: true });

  // The smooth picture comes as JPEG: the server counts the rects, the page decodes them.
  drawSmooth(v);
  await expect.poll(async () => (await devStats(page))['tight']['jpeg'], { timeout: 10_000 }).toBeGreaterThanOrEqual(1);
  await expect.poll(async () => (await desktopStats(page)).jpeg, { timeout: 10_000 }).toBeGreaterThanOrEqual(1);
  expect((await desktopStats(page)).video).toBeNull();
  await psnrAtLeast(page, v, PSNR_DB);
  expect((await hookOf(page).desktopSnapshot())?.rgbSha256).not.toBe(xwdRgbSha256(v).rgbSha256);

  // A watcher gets V, from salsa frame's picture of the same JPEGs.
  const context = await browser.newContext({ ignoreHTTPSErrors: true });
  try {
    const viewer = await context.newPage();
    await viewer.goto(await copiedJoinLink(page));
    await sessionOpen(viewer);
    await egressShown(viewer, 'v', 5000);
    await expect.poll(async () => (await desktopStats(viewer)).video?.keyframes ?? 0, { timeout: 5000 }).toBeGreaterThanOrEqual(1);
    expect((await desktopStats(viewer)).jpeg).toBe(0);
    await psnrAtLeast(viewer, v, PSNR_DB);
  } finally {
    await context.close();
  }
  // The opener stays on passthrough beside it.
  expect((await desktopStats(page)).egress).toBe('passthrough');
  expect((await devStats(page))['video']['frame']['jpeg_ms']['n']).toBeGreaterThanOrEqual(1);

  // The recording holds the JPEGs: its player decodes them, and ends on the picture.
  const id = await closeRecorded(page, state);
  await page.goto(appUrl(`recordings/${id}`));
  await expect(page.getByTestId('app-player-state')).toHaveText('Ready', { timeout: 15_000 });
  await page.getByTestId('app-player-speed').selectOption('4');
  await page.getByTestId('app-player-toggle').click();
  await expect(page.getByTestId('app-player-state')).toHaveText('Ended', { timeout: 30_000 });
  expect((await playerHook(page).desktopStats())?.jpeg).toBeGreaterThanOrEqual(1);
  await expect.poll(() => psnrAgainstXwd(page, v, 'app-player-element'), { timeout: 5000 }).toBeGreaterThanOrEqual(PSNR_DB);
});
