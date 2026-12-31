import { type Browser, type Page, expect, test } from '@playwright/test';

import { copiedJoinLink, hookOf, sessionOpen } from './app-helpers.ts';
import { clickXterm, desktopStats, detail, devStats, openDesktop, psnrAtLeast, toasts } from './desktop-app-helpers.ts';
import { type Desktop, desktopFor, env } from './desktop-helpers.ts';
import { playVideo } from './live-view-helpers.ts';

// Watching a desktop in the app: a joiner sees a still at once and
// then the shared watch rung's video, without restarting the opener's own stream; `?egress=stills`
// gives stills alone, at most two a second; and every participant sees who else is attached. The
// opener opens the target at its deep link, and each viewer joins from the session menu's join
// link (`/app/sessions/ID?kind=desktop`), in a context of its own. Each test has its own testenv
// and target, as desktop.spec.ts's.

test.use({ viewport: { width: 1400, height: 1300 } });

/** Legible: the luma PSNR the V tests ask of the canvas against xwd. */
const PSNR_DB = 40;

let desktop: Desktop | undefined;
const contexts: { close(): Promise<void> }[] = [];

test.afterEach(async () => {
  for (const c of contexts.splice(0)) await c.close();
  await desktop?.done();
  desktop = undefined;
});

/** Opens the opener's join link (with `extra` added to its query) in a page of its own, and waits
 * until the session is open there. */
async function joinPage(browser: Browser, opener: Page, extra = ''): Promise<Page> {
  const link = await copiedJoinLink(opener);
  const context = await browser.newContext({ ignoreHTTPSErrors: true });
  contexts.push(context);
  const viewer = await context.newPage();
  await viewer.goto(`${link}${extra}`);
  await sessionOpen(viewer);
  return viewer;
}

test("a viewer who joins sees a still at once, then video, and the opener's stream doesn't restart", async ({
  page,
  browser,
}) => {
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  const v = desktop.vnc;
  // The opener on V (on the loopback, a LAN, its default moves to passthrough a moment in).
  await openDesktop(page, desktop.target, 'v');
  await expect.poll(async () => (await desktopStats(page)).video?.keyframes ?? 0).toBe(1);
  for (let i = 0; i < 3; i++) {
    const viewer = await joinPage(browser, page);
    // A still within a second of the attachment, then the watch rung's key frame.
    await expect
      .poll(async () => (await desktopStats(viewer)).stills.reasons.join, { timeout: 1000 })
      .toBeGreaterThanOrEqual(1);
    await expect
      .poll(async () => (await desktopStats(viewer)).video?.keyframes ?? 0, { timeout: 5000 })
      .toBeGreaterThanOrEqual(1);
    await expect(await detail(viewer, 'egress')).toHaveText('V');
    if (i === 0) await psnrAtLeast(viewer, v, PSNR_DB);
  }
  // The opener's own stream never restarted for them.
  expect((await desktopStats(page)).video?.keyframes).toBe(1);
  await psnrAtLeast(page, v, PSNR_DB);
});

test("a viewer over WebTransport decodes the watch rung's droppable frames from frame streams", async ({
  page,
  browser,
}) => {
  // README §3a: a WebTransport watcher's droppable access units (every other one of the watch
  // rung's two layers) each ride a frame stream of their own. The viewer decodes them too: it
  // presents about as many frames as the rung encodes, not the half that its base layer is.
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  const video = await playVideo(desktop.vnc);
  try {
    await openDesktop(page, desktop.target);
    const viewer = await joinPage(browser, page, '&transport=webtransport');
    await expect(await detail(viewer, 'transport')).toHaveText(/webtransport/i);
    await expect
      .poll(async () => (await desktopStats(viewer)).video?.keyframes ?? 0, { timeout: 5000 })
      .toBeGreaterThanOrEqual(1);
    const watched = async () => {
      const stats = await devStats(page);
      const slot = (stats.video.slots as Record<string, any>[]).find((s) => s.rung === 'watch');
      return {
        encoded: stats.video.encode.rungs.watch.frames as number,
        streams: (slot?.frame_streams?.sent ?? 0) as number,
        presented: (await desktopStats(viewer)).video?.frames ?? 0,
      };
    };
    const before = await watched();
    await new Promise((resolve) => setTimeout(resolve, 3000));
    const after = await watched();
    const encoded = after.encoded - before.encoded;
    const presented = after.presented - before.presented;
    expect(after.streams - before.streams, `frame streams over 3 s (${encoded} encoded)`).toBeGreaterThanOrEqual(10);
    expect(presented, `presented of ${encoded} encoded`).toBeGreaterThanOrEqual(0.75 * encoded);
    // No video rule broken: the viewer's session is still open.
    await expect(viewer.getByTestId('app-session-status')).toHaveText('Open');
  } finally {
    video.kill('SIGTERM');
  }
});

test('a viewer with ?egress=stills sees the desktop as stills', async ({ page, browser }) => {
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  await openDesktop(page, desktop.target);
  const viewer = await joinPage(browser, page, '&egress=stills');
  await expect(await detail(viewer, 'egress')).toHaveText('Stills');
  await expect.poll(async () => (await desktopStats(viewer)).stills.count).toBeGreaterThanOrEqual(1);
  expect((await desktopStats(viewer)).video).toBeNull();
  // The opener types into the xterm for 3 s: the stills follow, at most two a second.
  await clickXterm(page);
  const before = (await desktopStats(viewer)).stills;
  const started = Date.now();
  while (Date.now() - started < 3000) {
    await page.keyboard.type('x');
    await page.waitForTimeout(100);
  }
  await page.waitForTimeout(600);
  const after = (await desktopStats(viewer)).stills;
  const seconds = (Date.now() - started) / 1000;
  expect(after.count).toBeGreaterThan(before.count);
  expect(after.count - before.count).toBeLessThanOrEqual(Math.ceil(2 * seconds) + 1);
  expect(after.reasons.stills).toBe(after.count);
  expect(after.last?.reason).toBe('stills');
  expect((await desktopStats(viewer)).video).toBeNull();
});

test('the opener sees who is watching, and a banner when someone joins', async ({ page, browser }) => {
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  await openDesktop(page, desktop.target);
  await expect(page.getByTestId('app-session-watchers')).toBeHidden();
  const viewer = await joinPage(browser, page);
  // The app's words: the opener is in control and is you, in one bracket.
  await expect(page.getByTestId('app-session-watchers')).toHaveText('Watching (2): dev (in control, you), dev');
  await expect(toasts(page, 'watching').locator('.ds-toast-text')).toHaveText('dev started watching');
  await expect(viewer.getByTestId('app-session-watchers')).toHaveText('Watching (2): dev (in control), dev (you)');
  // The viewer came with the list: it has no banner of its own.
  await expect(toasts(viewer, 'watching')).toHaveCount(0);
  const listed = await hookOf(viewer).watchers();
  expect(listed).toEqual({ count: 2, numbers: [1, 2], names: ['dev', 'dev'], roles: ['controller', 'viewer'], you: 2 });
  // The viewer is told, in its bar, that it only watches (and, as its tip, who is in control); the opener isn't.
  await expect(viewer.getByTestId('app-session-view-only')).toHaveText('View only');
  await expect(viewer.getByTestId('app-session-view-only')).toHaveAttribute('title', 'View only: dev is in control.');
  await expect(page.getByTestId('app-session-view-only')).toHaveCount(0);
  // Whoever reads the live sessions (the dev user does) has the way back to them beside it.
  await viewer.getByTestId('app-session-live').click();
  await expect(viewer).toHaveURL(/\/app\/live$/);
  await viewer.close();
  await expect(page.getByTestId('app-session-watchers')).toBeHidden({ timeout: 10_000 });
});
