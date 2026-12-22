import { type ChildProcess, spawn } from 'node:child_process';
import { existsSync } from 'node:fs';
import path from 'node:path';

import { expect, test } from '@playwright/test';

import { appUrl, copiedJoinLink, hookOf } from './app-helpers.ts';
import {
  clickXterm,
  desktopElement,
  desktopKeys,
  desktopPoint,
  desktopStats,
  egressShown,
  openDesktop,
  psnrAtLeast,
  withPreferences,
} from './desktop-app-helpers.ts';
import { type Desktop, env, fileHolds, pointerAt, presses, rdpDesktopFor, typeKeys, xEnv } from './desktop-helpers.ts';

// RDP desktops: an `rdp` target opens as a desktop over V. A
// desktop-mode browser (this suite's Chrome) opens one over passthrough by default
// (desktop-passthrough.spec.ts): the tests here that test V ask for it with `?egress=v`, and the
// rest don't depend on the egress. The adapter speaks RDP
// with IronRDP to FreeRDP's shadow server, `salsa frame` decodes its Planar stream (or its
// Progressive one), and the page shows the gateway's H.264. Keys go as scancodes. Each test has its own testenv (an Xvfb desktop with
// its xterm, and the shadow server) and its own target, password and pin, as desktop.spec.ts's do.
// V is lossy, so pictures are compared with the X server's by their luma PSNR. In the app:
// physical mode is the person's choice of a layout in Preferences (the old
// page's `?keyboard=physical`), and the old status bar's `egress: NAME` is the details' Egress.

test.use({ viewport: { width: 1400, height: 1300 } });

/** Legible: the luma PSNR asked of the canvas against xwd, as the V tests ask. */
const PSNR_DB = 40;
/** Left Shift's keysym (Shift_L). */
const SHIFT_LEFT = 0xffe1;

let desktop: Desktop | undefined;

test.afterEach(async () => {
  await desktop?.done();
  desktop = undefined;
});

// Physical mode: a layout chosen in Preferences keeps the scancodes.
test('an rdp desktop opens over V and takes typing as scancodes', async ({ page }) => {
  desktop = await rdpDesktopFor(env('SALSA_E2E_STATE'));
  const v = desktop.vnc;
  await withPreferences(page, { keyboard_layout: 'us' });
  await openDesktop(page, desktop.target, 'v');
  await egressShown(page, 'v');
  const stats = await desktopStats(page);
  expect(stats.egress).toBe('v');
  expect(stats.surface).toEqual([1024, 768]);
  expect(stats.video?.codec).toMatch(/^avc1\.[0-9a-f]{6}$/);
  // The open asked for the desktop panel's size, though the panel was hidden until this open,
  // the page's first: a host that honours `Open.size` gives a desktop that fills the panel (the
  // shadow server keeps its screen's size). The box's bounding size, floored so that a
  // request never exceeds it (at this ratio of 1, its device pixels), the width even.
  const asked = await hookOf(page).desktopRequested();
  const [boxWidth, boxHeight] = await desktopElement(page).evaluate((e) => {
    const r = e.getBoundingClientRect();
    return [Math.floor(r.width), Math.floor(r.height)];
  });
  expect(boxWidth).toBeGreaterThan(1024);
  expect(boxHeight).toBeGreaterThan(768);
  expect(asked).toEqual([boxWidth! - (boxWidth! % 2), boxHeight]);
  await psnrAtLeast(page, v, PSNR_DB, 10_000);
  await clickXterm(page);
  await typeKeys(page, 'echo typed-over-rdp > r.txt');
  await page.keyboard.press('Enter');
  await fileHolds(v, 'r.txt', 'typed-over-rdp', 3000);
  const keys = await desktopKeys(page);
  expect(keys.length).toBeGreaterThan(0);
  for (const k of keys) {
    expect(k.keysym).toBeNull();
    expect(typeof k.scancode).toBe('number');
  }
  // Enter is 0x1C.
  expect(keys.filter((k) => k.down).at(-1)?.scancode).toBe(0x1c);
});

// With `--codec progressive` the shadow server sends RemoteFX Progressive, as a Windows
// host does for images: one whole-screen stream a frame, about 32 times a second, changed or not.
// Progressive is lossy at the source (about 50 dB) and V is lossy again, so the picture still
// reaches 40 dB only because an unchanged repaint offers no picture, and V's refinement goes on.
test('an rdp desktop that sends Progressive shows over V and takes typing', async ({ page }) => {
  desktop = await rdpDesktopFor(env('SALSA_E2E_STATE'), ['--codec', 'progressive']);
  const v = desktop.vnc;
  await openDesktop(page, desktop.target, 'v');
  await egressShown(page, 'v');
  const stats = await desktopStats(page);
  expect(stats.egress).toBe('v');
  expect(stats.surface).toEqual([1024, 768]);
  await psnrAtLeast(page, v, PSNR_DB, 10_000);
  await clickXterm(page);
  await typeKeys(page, 'echo typed-over-progressive > p.txt');
  await page.keyboard.press('Enter');
  await fileHolds(v, 'p.txt', 'typed-over-progressive', 3000);
});

test('pointer moves, buttons and the wheel reach the rdp desktop at their position', async ({ page }) => {
  desktop = await rdpDesktopFor(env('SALSA_E2E_STATE'));
  const v = desktop.vnc;
  await openDesktop(page, desktop.target);
  const p = await desktopPoint(page, 300, 200);
  await page.mouse.move(p.x, p.y);
  await expect.poll(() => pointerAt(v), { timeout: 2000 }).toEqual({ x: 300, y: 200 });

  // Clicks on the root window, outside the xterm, as xev sees them.
  const xev: ChildProcess = spawn('xev', ['-root', '-event', 'button'], { env: xEnv(v.display) });
  let out = '';
  xev.stdout!.on('data', (d: Buffer) => {
    out += d.toString();
  });
  try {
    const at = await desktopPoint(page, 900, 700);
    // xev has no ready signal: click until its first line appears, elsewhere than `at`.
    const warm = await desktopPoint(page, 850, 650);
    await expect
      .poll(
        async () => {
          await page.mouse.click(warm.x, warm.y);
          return out.includes('ButtonPress');
        },
        { timeout: 5000 },
      )
      .toBe(true);
    const before = presses(out).length;
    await page.mouse.click(at.x, at.y);
    await page.mouse.click(at.x, at.y, { button: 'middle' });
    await page.mouse.click(at.x, at.y, { button: 'right' });
    await page.mouse.wheel(0, -50);
    await page.mouse.wheel(0, 50);
    await expect.poll(() => presses(out).slice(before), { timeout: 3000 }).toEqual([1, 2, 3, 4, 5]);
  } finally {
    xev.kill();
  }
});

test('keys held when the page loses focus are released in an rdp session', async ({ page }) => {
  desktop = await rdpDesktopFor(env('SALSA_E2E_STATE'));
  const v = desktop.vnc;
  await openDesktop(page, desktop.target);
  await clickXterm(page);
  // Shift held as the desktop's text field loses focus: the page releases it. In the default
  // mode (translated) the release is a keysym, as the press was.
  await page.keyboard.down('Shift');
  await desktopElement(page).getByTestId('desktop-input').evaluate((el) => el.blur());
  await page.keyboard.up('Shift');
  const keys = await desktopKeys(page);
  expect(keys.at(-1)).toMatchObject({ keysym: SHIFT_LEFT, scancode: null, down: false });
  // Typed after the focus comes back, `a` is a lower-case a: the target's Shift is up.
  await clickXterm(page);
  await typeKeys(page, 'echo a > lower.txt');
  await page.keyboard.press('Enter');
  await fileHolds(v, 'lower.txt', 'a');
});

test("a viewer who joins an rdp session sees it over V and can't type into it", async ({ page, browser }) => {
  desktop = await rdpDesktopFor(env('SALSA_E2E_STATE'));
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
    // The session's cursor came with the join, though no pointer moved.
    expect((await desktopStats(viewer)).cursor).not.toBeNull();
    // The pointer is over the xterm already (the controller's), so keys would reach it.
    await clickXterm(page);
    await clickXterm(viewer);
    await typeKeys(viewer, 'echo from-viewer > viewer.txt');
    await viewer.keyboard.press('Enter');
    await viewer.waitForTimeout(1500);
    expect(existsSync(path.join(v.dir, 'viewer.txt'))).toBe(false);
  } finally {
    await context.close();
  }
});

test('a dropped connection resumes an rdp session from a key frame', async ({ page }) => {
  desktop = await rdpDesktopFor(env('SALSA_E2E_STATE'));
  const v = desktop.vnc;
  await openDesktop(page, desktop.target, 'v');
  const before = (await desktopStats(page)).video?.keyframes ?? 0;
  expect(before).toBeGreaterThanOrEqual(1);
  await hookOf(page).dropConnection();
  await expect(page.getByTestId('app-session-status')).toHaveText('Open', { timeout: 10_000 });
  await expect
    .poll(async () => (await desktopStats(page)).video?.keyframes ?? 0, { timeout: 10_000 })
    .toBeGreaterThan(before);
  await psnrAtLeast(page, v, PSNR_DB);
  await clickXterm(page);
  await typeKeys(page, 'echo resumed-over-rdp > resumed.txt');
  await page.keyboard.press('Enter');
  await fileHolds(v, 'resumed.txt', 'resumed-over-rdp');
});

test('an rdp target refuses ?egress=rects', async ({ page }) => {
  desktop = await rdpDesktopFor(env('SALSA_E2E_STATE'));
  await page.goto(appUrl(`targets/${desktop.target}?egress=rects`));
  await expect(page.getByTestId('app-session-status')).toHaveText('Failed');
  await expect(page.getByTestId('app-session-error')).toHaveAttribute('data-code', 'egress_unsupported');
  expect((await hookOf(page).state())?.error).toBe('egress_unsupported');
  // No session opened.
  expect((await hookOf(page).state())?.session).toBeNull();
});
