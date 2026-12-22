import { expect, test } from '@playwright/test';

import { desktopStats, devStats, egressShown, openDesktop, psnrAtLeast } from './desktop-app-helpers.ts';
import { type Desktop, env, fileHolds, rdpDesktopFor, x11 } from './desktop-helpers.ts';

// Codec payloads over 1 MiB (README §6b, rule 9): FreeRDP's shadow server sends its whole screen as
// one Planar bitmap, so a screen of random text that scrolls every frame comes as payloads of a few
// megabytes. The adapter forwards each as `CodecPart`s of its first bytes and then its `Codec`, every
// message within 1 MiB, and the page's display worker joins them before it draws: the session goes on
// over passthrough, drawn right.

test.use({ viewport: { width: 1400, height: 1300 } });

/** Legible: the luma PSNR asked of the canvas against xwd, as desktop-rdp.spec.ts asks. */
const PSNR_DB = 40;
/** The most bytes one message carries of a payload (`MAX_PART`). */
const MAX_PART = 1_048_512;

let desktop: Desktop | undefined;

test.afterEach(async () => {
  await desktop?.done();
  desktop = undefined;
});

test('a host whose codec payloads are over 1 MiB is drawn over passthrough, its payloads in parts', async ({ page }) => {
  desktop = await rdpDesktopFor(env('SALSA_E2E_STATE'), ['--size', '1280x1024']);
  const v = desktop.vnc;
  // The xterm fills the screen, so that what it prints changes the whole screen.
  const xterm = x11(v, 'xdotool', ['search', '--class', 'xterm']).toString().trim().split('\n')[0]!;
  x11(v, 'xdotool', ['windowsize', xterm, '1280', '1024']);
  await openDesktop(page, desktop.target);
  await egressShown(page, 'passthrough');
  await psnrAtLeast(page, v, PSNR_DB);
  // One burst of random text, about ten screens of it, then a mark that it ended.
  x11(v, 'xdotool', ['mousemove', '200', '100']);
  x11(v, 'xdotool', ['type', '--delay', '5', 'head -c 120000 /dev/urandom | base64 -w 200; echo printed > p.txt']);
  x11(v, 'xdotool', ['key', 'Return']);
  await fileHolds(v, 'p.txt', 'printed', 15_000);
  await expect.poll(async () => (await devStats(page))['gfx']?.payload_max ?? 0, { timeout: 5000 }).toBeGreaterThan(MAX_PART);
  // Every payload joined and drawn: the page's display isn't broken, and shows the screen.
  await psnrAtLeast(page, v, PSNR_DB);
  expect((await desktopStats(page)).egress).toBe('passthrough');
});
