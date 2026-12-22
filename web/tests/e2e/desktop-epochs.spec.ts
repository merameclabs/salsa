import { expect, test } from '@playwright/test';

import { copiedJoinLink, hookOf } from './app-helpers.ts';
import {
  clickXterm,
  desktopStats,
  devStats,
  egressShown,
  openDesktop,
  pixelsEqualXwd,
  psnrAtLeast,
  sessionId,
  setVisibility,
} from './desktop-app-helpers.ts';
import { type Desktop, env, fileHolds, framePid, rdpDesktopFor, typeKeys } from './desktop-helpers.ts';

// A full primary's return to passthrough at an Epoch. Each test has a
// testenv of its own whose shadow server resets its graphics pipeline in-channel (`--gfx-reset`,
// Planar), on the shared `full` server: the gateway's forced Epoch brings the page back from V.
// Each test opens its own session, so the 600 s rule never spans two tests. In the app:
// the old status bar's `egress: NAME` is the session details' Egress.

test.use({ viewport: { width: 1400, height: 1300 } });

let desktop: Desktop | undefined;

test.afterEach(async () => {
  await desktop?.done();
  desktop = undefined;
});

test('a passthrough primary away past its grace returns to passthrough at the next Epoch', async ({ page }) => {
  desktop = await rdpDesktopFor(env('SALSA_E2E_STATE'), ['--gfx-reset'], { probe: [] });
  const v = desktop.vnc;
  await openDesktop(page, desktop.target);
  await egressShown(page, 'passthrough');
  await setVisibility(page, 'hidden', 500);
  await page.waitForTimeout(1500);
  expect((await devStats(page))['video']['primary']['lapsed']).toBe(true);
  await setVisibility(page, null);
  // V for a moment, then passthrough at the forced Epoch.
  await egressShown(page, 'passthrough', 5000);
  await expect.poll(async () => (await desktopStats(page)).epoch, { timeout: 5000 }).toBe(2);
  expect((await desktopStats(page)).video).toBeNull();
  const stats = await devStats(page);
  expect(stats['video']['epochs']['forced']).toBe(1);
  expect(stats['video']['primary']['attached']).toBe(true);
  await clickXterm(page);
  await typeKeys(page, 'echo returned > rt.txt');
  await page.keyboard.press('Enter');
  await fileHolds(v, 'rt.txt', 'returned', 3000);
  await pixelsEqualXwd(page, v);
});

test('a full primary that lost its WebGL context returns to passthrough at the next Epoch', async ({ page }) => {
  desktop = await rdpDesktopFor(env('SALSA_E2E_STATE'), ['--gfx-reset'], { probe: [] });
  const v = desktop.vnc;
  await openDesktop(page, desktop.target);
  await egressShown(page, 'passthrough');
  await hookOf(page).loseGl();
  await expect.poll(async () => (await desktopStats(page)).lost, { timeout: 5000 }).toBe(1);
  await egressShown(page, 'passthrough', 5000);
  await expect.poll(async () => (await desktopStats(page)).epoch, { timeout: 5000 }).toBe(2);
  expect((await desktopStats(page)).lost).toBe(1);
  await clickXterm(page);
  await typeKeys(page, 'echo returned-after-lost > rl.txt');
  await page.keyboard.press('Enter');
  await fileHolds(v, 'rl.txt', 'returned-after-lost', 3000);
  await pixelsEqualXwd(page, v);
});

test('a salsa frame a second behind the passthrough primary is detached: its watcher waits behind a line, and both come back at an Epoch', async ({
  page,
  browser,
}) => {
  // salsa frame, stopped, no longer holds the
  // primary's acks; the V watcher's picture pauses, and a new salsa frame starts at a forced Epoch.
  desktop = await rdpDesktopFor(env('SALSA_E2E_STATE'), ['--gfx-reset'], { probe: [] });
  const v = desktop.vnc;
  await openDesktop(page, desktop.target);
  await egressShown(page, 'passthrough');
  const context = await browser.newContext({ ignoreHTTPSErrors: true });
  const viewer = await context.newPage();
  const id = await sessionId(page);
  const stopped = framePid(id);
  expect(stopped).toBeGreaterThan(0);
  let again = 0;
  try {
    await viewer.goto(await copiedJoinLink(page));
    await expect(viewer.getByTestId('app-session-status')).toHaveText('Open');
    await egressShown(viewer, 'v', 5000);
    await expect(viewer.getByTestId('app-session-picture')).toBeHidden();
    process.kill(stopped, 'SIGSTOP');
    // The person types, a key every 150 ms: the screen changes, and a second later salsa frame,
    // which composes none of it, is detached. The typing holds the forced Epoch back (it waits for
    // a second with no input, 10 s at most), so the watcher's line shows meanwhile; and the primary
    // isn't held back: what it types reaches the shell.
    await clickXterm(page);
    const typed = (async () => {
      for (const c of 'echo primary-on > on.txt') {
        await typeKeys(page, c);
        await page.waitForTimeout(150);
      }
      await page.keyboard.press('Enter');
    })();
    await expect(viewer.getByTestId('app-session-picture')).toBeVisible({ timeout: 3000 });
    // No promise of "a moment": a second detach within 10 minutes of a forced Epoch waits that long
    // while the person drives.
    await expect(viewer.getByTestId('app-session-picture')).toHaveText('The picture is paused while the server catches up. It comes back on its own.');
    await expect(page.getByTestId('app-session-picture')).toBeHidden();
    await typed;
    await fileHolds(v, 'on.txt', 'primary-on', 3000);
    // A new salsa frame at the forced Epoch, once nothing has been typed for a second: the line
    // goes, and the watcher's picture is the screen's again.
    await expect(viewer.getByTestId('app-session-picture')).toBeHidden({ timeout: 15_000 });
    const stats = await devStats(page);
    expect(stats['video']['restart']['detaches']).toBe(1);
    expect(stats['video']['restart']['restarts']).toBe(0);
    expect(stats['video']['epochs']['forced']).toBe(1);
    expect(framePid(id)).not.toBe(stopped);
    expect((await desktopStats(page)).egress).toBe('passthrough');
    await psnrAtLeast(viewer, v, 30, 15_000);
    await pixelsEqualXwd(page, v);

    // A second detach, within 10 minutes of that forced Epoch: the time rule holds its Epoch back
    // while the person drives, but not once they have left. Then it is asked for at once, as a
    // crash restart's is, and the watcher's picture comes back.
    again = framePid(id);
    process.kill(again, 'SIGSTOP');
    for (const c of 'echo again') {
      await typeKeys(page, c);
      await page.waitForTimeout(150);
    }
    await expect(viewer.getByTestId('app-session-picture')).toBeVisible({ timeout: 3000 });
    await viewer.waitForTimeout(2000);
    await expect(viewer.getByTestId('app-session-picture')).toBeVisible();
    await page.close();
    await expect(viewer.getByTestId('app-session-picture')).toBeHidden({ timeout: 10_000 });
    await expect(viewer.getByTestId('app-session-status')).toHaveText('Open');
    const after = await devStats(viewer);
    expect(after['video']['restart']['detaches']).toBe(2);
    expect(after['video']['epochs']['forced']).toBe(2);
    await psnrAtLeast(viewer, v, 30, 15_000);
  } finally {
    for (const pid of [stopped, again].filter((p) => p > 0)) {
      try {
        process.kill(pid, 'SIGCONT');
      } catch {
        // Detached: it was killed.
      }
    }
    await context.close();
  }
});

// ARC reconnects: the plain shadow server confirms a
// re-advertise and doesn't reset, as every Windows Server does, so its probe stores "no in-channel
// reset", and its sessions' Epochs are ARC reconnects: a new connection, whose graphics pipeline's
// confirm is the Epoch.

test('on a host that does not reset in-channel, a primary away past its grace returns to passthrough at an ARC reconnect', async ({
  page,
}) => {
  desktop = await rdpDesktopFor(env('SALSA_E2E_STATE'), [], { probe: [] });
  const v = desktop.vnc;
  await openDesktop(page, desktop.target);
  await egressShown(page, 'passthrough');
  expect((await devStats(page))['video']['epochs']['mode']).toBe('reconnect');
  await setVisibility(page, 'hidden', 500);
  await page.waitForTimeout(1500);
  expect((await devStats(page))['video']['primary']['lapsed']).toBe(true);
  await setVisibility(page, null);
  // V for a moment, then passthrough at the reconnect's Epoch.
  await egressShown(page, 'passthrough', 15_000);
  await expect.poll(async () => (await desktopStats(page)).epoch, { timeout: 5000 }).toBe(2);
  const stats = await devStats(page);
  expect(stats['video']['epochs']['forced']).toBe(1);
  expect(stats['gfx']['reconnects']).toBe(1);
  expect(stats['video']['primary']['attached']).toBe(true);
  await clickXterm(page);
  await typeKeys(page, 'echo reconnected > arc.txt');
  await page.keyboard.press('Enter');
  await fileHolds(v, 'arc.txt', 'reconnected', 3000);
  await pixelsEqualXwd(page, v);
});

test('on a host that does not reset in-channel, a full desktop whose salsa frame dies restarts it at an ARC reconnect, and goes on', async ({
  page,
}) => {
  desktop = await rdpDesktopFor(env('SALSA_E2E_STATE'), [], { probe: [] });
  const v = desktop.vnc;
  await openDesktop(page, desktop.target);
  await egressShown(page, 'passthrough');
  const id = await sessionId(page);
  const killed = framePid(id);
  expect(killed).toBeGreaterThan(0);
  process.kill(killed, 'SIGKILL');
  await expect
    .poll(async () => (await devStats(page))['video']['restart']['restarts'], { timeout: 15_000 })
    .toBe(1);
  await expect.poll(async () => (await devStats(page))['gfx']['reconnects'], { timeout: 15_000 }).toBe(1);
  await expect.poll(() => framePid(id), { timeout: 15_000 }).not.toBe(killed);
  expect(framePid(id)).toBeGreaterThan(0);
  await expect(page.getByTestId('app-session-status')).toHaveText('Open');
  await clickXterm(page);
  await typeKeys(page, 'echo restarted > arc-restart.txt');
  await page.keyboard.press('Enter');
  await fileHolds(v, 'arc-restart.txt', 'restarted', 3000);
  await pixelsEqualXwd(page, v);
});
