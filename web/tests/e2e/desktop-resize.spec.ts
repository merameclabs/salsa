import { expect, test } from '@playwright/test';

import { copiedJoinLink, hookOf } from './app-helpers.ts';
import {
  clickXterm,
  closeSession,
  desktopDrawn,
  desktopElement,
  desktopPoint,
  desktopResize,
  desktopStats,
  devStats,
  displayShown,
  fullScreened,
  openDesktop,
  pixelsEqualXwd,
  pointersSent,
  presents,
  reopen,
  shownCanvas,
  withPreferences,
  zoomTo,
} from './desktop-app-helpers.ts';
import { type Desktop, desktopFor, env, fileHolds, pointerAt, rdpDesktopFor, requestFor, screenSize, typeKeys } from './desktop-helpers.ts';

// The desktop follows the window. A vnc desktop does too (its
// tests are the last two here). The page that opened an rdp session asks
// for its box again (channel 1's `Resize`) once a change has stood for 250 ms; the adapter asks the
// host on the Display Control channel, one change at a time; the host (`testenv rdp --resize`:
// Xvnc, and the patched shadow server's DISP) resizes, and the picture follows. At a ratio of 1,
// so a request is the box's CSS size, floored, the width even.
//
// In the app: the box is the session element's, which the app's
// layout sizes from the window; the old status bar's `display: …` is the element's public
// `details`, and full screen is the session's Full screen button.

test.use({ viewport: { width: 1400, height: 1300 } });

let desktop: Desktop | undefined;

test.afterEach(async () => {
  await desktop?.done();
  desktop = undefined;
});

/** Waits until the surface, and the testenv's X screen when given, are `size`. */
async function surfaceIs(page: import('@playwright/test').Page, size: [number, number], v?: Desktop['vnc']) {
  await expect.poll(async () => (await desktopStats(page)).surface, { timeout: 5000 }).toEqual(size);
  if (v !== undefined) await expect.poll(() => screenSize(v), { timeout: 5000 }).toEqual(size);
}

/** The request the page's box makes now, at a ratio of 1. */
async function boxRequest(page: import('@playwright/test').Page): Promise<[number, number]> {
  return requestFor((await desktopResize(page)).box, 1);
}

test('the desktop follows the window once a resize ends', async ({ page }) => {
  desktop = await rdpDesktopFor(env('SALSA_E2E_STATE'), ['--resize']);
  const v = desktop.vnc;
  await openDesktop(page, desktop.target);
  // At connect the host kept its 1024 x 768; the adapter's first layout gives it the Open's size.
  const open = (await desktopResize(page)).open;
  expect(open?.scale).toBe(100);
  await surfaceIs(page, [open!.width, open!.height], v);
  await displayShown(page, open!.width, open!.height);
  const sentBefore = (await devStats(page)).disp.sent as number;
  expect((await desktopResize(page)).sent).toEqual([]);
  // A drag: six sizes 40 ms apart. One Resize, at least 250 ms after the box last changed (timed
  // in the page, on the hook's clock).
  await desktopElement(page).evaluate((e) => {
    const w = window as unknown as { boxChanged: number };
    new ResizeObserver(() => (w.boxChanged = performance.timeOrigin + performance.now())).observe(e.shadowRoot!.querySelector('.session')!);
  });
  for (const [w, h] of [
    [1350, 1250],
    [1300, 1200],
    [1250, 1100],
    [1200, 1000],
    [1150, 850],
    [1100, 750],
  ] as const) {
    await page.setViewportSize({ width: w, height: h });
    await page.waitForTimeout(40);
  }
  const want = await boxRequest(page);
  await expect.poll(async () => (await desktopResize(page)).sent.length, { timeout: 3000 }).toBe(1);
  await page.waitForTimeout(500);
  const sent = (await desktopResize(page)).sent;
  expect(sent).toHaveLength(1);
  expect([sent[0]!.width, sent[0]!.height, sent[0]!.scale]).toEqual([...want, 100]);
  const changed = await page.evaluate(() => (window as unknown as { boxChanged: number }).boxChanged);
  expect(sent[0]!.at - changed).toBeGreaterThanOrEqual(250);
  await surfaceIs(page, want, v);
  await displayShown(page, want[0], want[1]);
  expect((await devStats(page)).disp.sent).toBe(sentBefore + 1);
});

test('full screen resizes the desktop to the screen, and leaving it resizes it back', async ({ page }) => {
  desktop = await rdpDesktopFor(env('SALSA_E2E_STATE'), ['--resize']);
  const v = desktop.vnc;
  await openDesktop(page, desktop.target);
  const windowed = await boxRequest(page);
  await surfaceIs(page, windowed, v);
  await page.getByTestId('app-session-fullscreen').click();
  await expect(fullScreened(page)).toHaveCount(1);
  await expect.poll(() => boxRequest(page)).not.toEqual(windowed);
  const full = await boxRequest(page);
  await surfaceIs(page, full, v);
  await page.evaluate(() => document.exitFullscreen());
  await expect(fullScreened(page)).toHaveCount(0);
  expect(await boxRequest(page)).toEqual(windowed);
  await surfaceIs(page, windowed, v);
});

test("a viewer's page never resizes the session", async ({ page, browser }) => {
  desktop = await rdpDesktopFor(env('SALSA_E2E_STATE'), ['--resize']);
  const v = desktop.vnc;
  await openDesktop(page, desktop.target);
  const size = await boxRequest(page);
  await surfaceIs(page, size, v);
  const link = await copiedJoinLink(page);
  const context = await browser.newContext({ ignoreHTTPSErrors: true, viewport: { width: 900, height: 700 } });
  try {
    const viewer = await context.newPage();
    await viewer.goto(link);
    await desktopDrawn(viewer);
    expect((await hookOf(viewer).state())?.role).toBe('viewer');
    await viewer.setViewportSize({ width: 800, height: 600 });
    await viewer.waitForTimeout(800);
    const view = await desktopResize(viewer);
    expect(view.owner).toBe(false);
    expect(view.sent).toEqual([]);
    expect(view.open).toBeNull();
    // The session keeps the controller's size. The viewer's window is smaller: it shows the
    // desktop fitted to its box, and at 100% one CSS pixel a pixel.
    expect(await screenSize(v)).toEqual(size);
    expect((await desktopStats(viewer)).surface).toEqual(size);
    const box = (await desktopResize(viewer)).box;
    const fit = Math.max(size[0] / box[0], size[1] / box[1]);
    expect(fit).toBeGreaterThan(1);
    await expect.poll(async () => (await desktopResize(viewer)).shown).toBeCloseTo(fit, 6);
    await zoomTo(viewer, '100', 1);
    const shown = await shownCanvas(viewer).evaluate((c) => c.getBoundingClientRect().width);
    expect(shown).toBe(size[0]);
    await displayShown(viewer, size[0], size[1]);
  } finally {
    await context.close();
  }
});

test('a host without display control keeps its size, and typing still works', async ({ page }) => {
  desktop = await rdpDesktopFor(env('SALSA_E2E_STATE'));
  const v = desktop.vnc;
  // Physical mode: '>' types as scancodes (FreeRDP's X11 shadow server drops Unicode events). The
  // old page's `?keyboard=physical` is the person's layout, US, in the app.
  await withPreferences(page, { keyboard_layout: 'us' });
  await openDesktop(page, desktop.target);
  await surfaceIs(page, [1024, 768]);
  await page.setViewportSize({ width: 1200, height: 1000 });
  await expect.poll(async () => (await desktopResize(page)).sent.length, { timeout: 3000 }).toBe(1);
  const disp = (await devStats(page)).disp;
  expect(disp.ready).toBe(false);
  expect(disp.sent).toBe(0);
  await page.waitForTimeout(1000);
  expect((await desktopStats(page)).surface).toEqual([1024, 768]);
  expect(await screenSize(v)).toEqual([1024, 768]);
  await clickXterm(page);
  await typeKeys(page, 'echo still-works > s.txt');
  await page.keyboard.press('Enter');
  await fileHolds(v, 's.txt', 'still-works', 3000);
});

test('a vnc desktop follows the window in CSS pixels once a resize ends', async ({ page }) => {
  // A vnc Open asks for no size. Once the session is open the page asks for its box, in
  // CSS pixels at 100%, and again once a change has stood for 250 ms; the adapter asks the server
  // with SetDesktopSize (TigerVNC's Xvnc takes it), and the picture follows.
  desktop = await desktopFor(env('SALSA_E2E_STATE'), ['--server', 'tigervnc']);
  const v = desktop.vnc;
  await openDesktop(page, desktop.target);
  const first = await boxRequest(page);
  await surfaceIs(page, first, v);
  await displayShown(page, first[0], first[1]);
  let view = await desktopResize(page);
  expect(view.owner).toBe(true);
  expect(view.open).toBeNull();
  expect(view.k).toBe(1);
  expect(view.sent.map((r) => [r.width, r.height, r.scale])).toEqual([[...first, 100]]);
  await page.setViewportSize({ width: 1100, height: 900 });
  await expect.poll(() => boxRequest(page)).not.toEqual(first);
  const want = await boxRequest(page);
  await surfaceIs(page, want, v);
  await displayShown(page, want[0], want[1]);
  view = await desktopResize(page);
  expect(view.sent.map((r) => [r.width, r.height, r.scale])).toEqual([
    [...first, 100],
    [...want, 100],
  ]);
  await clickXterm(page);
  await typeKeys(page, 'echo vnc-resized > r.txt');
  await page.keyboard.press('Enter');
  await fileHolds(v, 'r.txt', 'vnc-resized', 3000);
});

test("a vnc session's Resizes are its own, after an rdp one on the same page sent some", async ({ page }) => {
  // `sent` is each session's own, as `open` is. The vnc one is x11vnc's,
  // which has ExtendedDesktopSize and refuses every SetDesktopSize: it keeps its size, and the
  // session goes on taking keys.
  desktop = await rdpDesktopFor(env('SALSA_E2E_STATE'), ['--resize']);
  const vnc = await desktopFor(env('SALSA_E2E_STATE'));
  try {
    await openDesktop(page, desktop.target);
    await page.setViewportSize({ width: 1200, height: 1000 });
    await expect.poll(async () => (await desktopResize(page)).sent.length, { timeout: 3000 }).toBe(1);
    // In the app, the next session on the page is opened from home, where Close goes.
    await closeSession(page);
    await reopen(page, vnc.target);
    await expect.poll(async () => (await desktopStats(page)).frames, { timeout: 10_000 }).toBeGreaterThan(0);
    await expect.poll(async () => (await desktopResize(page)).sent.length, { timeout: 3000 }).toBe(1);
    let view = await desktopResize(page);
    expect(view.owner).toBe(true);
    expect(view.open).toBeNull();
    expect(view.sent.map((r) => [r.width, r.height, r.scale])).toEqual([[...(await boxRequest(page)), 100]]);
    await page.setViewportSize({ width: 1100, height: 900 });
    await expect.poll(async () => (await desktopResize(page)).sent.length, { timeout: 3000 }).toBe(2);
    view = await desktopResize(page);
    expect(view.sent.map((r) => [r.width, r.height, r.scale])[1]).toEqual([...(await boxRequest(page)), 100]);
    await page.waitForTimeout(800);
    expect((await desktopStats(page)).surface).toEqual([1024, 768]);
    expect(await screenSize(vnc.vnc)).toEqual([1024, 768]);
    await clickXterm(page);
    await typeKeys(page, 'echo vnc-kept > k.txt');
    await page.keyboard.press('Enter');
    await fileHolds(vnc.vnc, 'k.txt', 'vnc-kept', 3000);
  } finally {
    await vnc.done();
  }
});

test('a click while a new size waits for its first picture lands on what is seen under it, or nowhere', async ({ page }) => {
  desktop = await desktopFor(env('SALSA_E2E_STATE'));
  const v = desktop.vnc;
  await openDesktop(page, desktop.target, 'rects');
  const click = async (x: number, y: number) => {
    const at = await desktopPoint(page, x, y);
    await page.mouse.click(at.x, at.y);
  };
  // Every place is beside the xterm, which draws anew as the pointer comes or goes.
  await click(700, 500);
  await expect.poll(() => pointerAt(v)).toEqual({ x: 700, y: 500 });
  await pixelsEqualXwd(page, v);
  // The host's desktop became larger: the picture shown is still the one before, in its box.
  const shown = (await presents(page)).length;
  const before = await desktopPoint(page, 850, 600);
  await hookOf(page).desktopSurface(1312, 1212);
  expect(await desktopPoint(page, 850, 600)).toEqual(before);
  await click(850, 600);
  await expect.poll(() => pointerAt(v)).toEqual({ x: 850, y: 600 });
  // Smaller: a place it still has is clicked, one it no longer has isn't.
  await hookOf(page).desktopSurface(640, 480);
  await click(620, 450);
  await expect.poll(() => pointerAt(v)).toEqual({ x: 620, y: 450 });
  // What the page sent is counted once the last click's release is in: the desktop has the pointer
  // before the page has heard that all three were sent. Each click is a motion, a press, a release.
  const buttons = async () => (await pointersSent(page)).map((p) => p.buttons);
  const three = [0, 1, 0, 0, 1, 0, 0, 1, 0];
  await expect.poll(buttons).toEqual(three);
  const gone = await desktopPoint(page, 850, 600);
  await page.mouse.move(gone.x, gone.y);
  await page.mouse.down();
  expect(pointerAt(v)).toEqual({ x: 620, y: 450 });
  // Of that click only the release goes, which always does. They go in order, so the next click's
  // being in says that nothing else went.
  await page.mouse.up();
  await click(620, 450);
  await expect.poll(buttons).toEqual([...three, 0, 0, 1, 0]);
  // No new picture came in between, which would have ended the wait.
  expect((await presents(page)).length).toBe(shown);
});
