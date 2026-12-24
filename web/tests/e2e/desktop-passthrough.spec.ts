import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import { expect, test } from '@playwright/test';

import { copiedJoinLink, hookOf } from './app-helpers.ts';
import {
  canvasShowsPicture,
  clickXterm,
  closeSession,
  composeWith,
  desktopElement,
  desktopSnapshot,
  desktopStats,
  devStats,
  egressShown,
  openDesktop,
  pixelsEqualXwd,
  psnrAtLeast,
  reopen,
  replayPage,
  sessionId,
} from './desktop-app-helpers.ts';
import { type Desktop, env, fileHolds, gfxReplay, rdpDesktopFor, sessionProcesses, typeKeys, x11 } from './desktop-helpers.ts';

// Passthrough: an rdp target opens, in a browser with WebGL2, the WASM codecs and
// WebCodecs (the suite's Chrome), as the target's own display stream, which the page decodes with
// IronRDP's decoders compiled to WebAssembly and composes with WebGL2. Lossless codecs make its
// picture the X screen's exactly. Viewers that join, and a primary that resumes without its
// picture, get V (one that keeps it continues over passthrough, desktop-lifecycle.spec.ts).
// A lean target (`salsa target add --class lean`) runs such a session's adapter alone. In the app:
// a session opened again after Close is a new element, with canvases of its
// own (the old page's one desktop kept its canvases from session to session).

test.use({ viewport: { width: 1400, height: 1300 } });

/** The luma PSNR asked of a Progressive composite against xwd: a lossy codec, the same one salsa
 * frame decodes. */
const PROGRESSIVE_DB = 44;

let desktop: Desktop | undefined;

test.afterEach(async () => {
  await desktop?.done();
  desktop = undefined;
});

const fixtures = fileURLToPath(new URL('../../../testdata/rdp/gfx/', import.meta.url));

test('an rdp desktop opens over passthrough and is the X screen exactly', async ({ page }) => {
  desktop = await rdpDesktopFor(env('SALSA_E2E_STATE'));
  const v = desktop.vnc;
  // The page's defaults: no ?egress=.
  await openDesktop(page, desktop.target);
  await egressShown(page, 'passthrough');
  const stats = await desktopStats(page);
  expect(stats.egress).toBe('passthrough');
  expect(stats.surface).toEqual([1024, 768]);
  expect(stats.passthrough?.pool).toBeGreaterThanOrEqual(2);
  expect(stats.passthrough?.output).toEqual([1024, 768]);
  expect(stats.video).toBeNull();
  await expect(desktopElement(page).getByTestId('desktop-gl')).toBeVisible();
  await expect(desktopElement(page).getByTestId('desktop-canvas')).toBeHidden();
  await pixelsEqualXwd(page, v, 10_000);
  await clickXterm(page);
  await typeKeys(page, 'echo typed-over-passthrough > pt.txt');
  await page.keyboard.press('Enter');
  await fileHolds(v, 'pt.txt', 'typed-over-passthrough', 3000);
  expect((await desktopStats(page)).passthrough?.codecs['planar']).toBeGreaterThan(0);
  // RDP QoE frame acks: each ack the shadow server got had its QoE ack, with the page's decode
  // and render time once it presented.
  const dev = await devStats(page);
  expect(dev['gfx']['acked']).toBeGreaterThan(0);
  expect(dev['gfx']['qoe']['acks']).toBe(dev['gfx']['acked']);
  expect(dev['video']['primary']['render_ms']).toEqual(expect.any(Number));
});

test('the passthrough canvas shows every present, and again after a reopen', async ({ page }) => {
  desktop = await rdpDesktopFor(env('SALSA_E2E_STATE'));
  const v = desktop.vnc;
  // What the page shows (a screenshot of the canvas), not only the composite the hook reads: a
  // present of blits alone must survive the drawing buffer's lazy clear after a commit.
  const shows = () =>
    expect.poll(() => canvasShowsPicture(page, 'desktop-gl'), { timeout: 10_000, intervals: [200, 300, 500] }).toBe(true);
  await openDesktop(page, desktop.target);
  await egressShown(page, 'passthrough');
  await pixelsEqualXwd(page, v, 10_000);
  await shows();
  // Later frames, at the canvas's size: none resizes it.
  const before = (await desktopStats(page)).passthrough?.frames ?? 0;
  await clickXterm(page);
  await typeKeys(page, 'echo shown-after-the-first-present > shown.txt');
  await page.keyboard.press('Enter');
  await fileHolds(v, 'shown.txt', 'shown-after-the-first-present', 3000);
  await expect.poll(async () => (await desktopStats(page)).passthrough?.frames ?? 0).toBeGreaterThan(before);
  await pixelsEqualXwd(page, v, 10_000);
  await shows();
  // A second session in the same page, from home after Close.
  await closeSession(page);
  await reopen(page, desktop.target);
  await egressShown(page, 'passthrough');
  await pixelsEqualXwd(page, v, 10_000);
  await shows();
});

test("Progressive over passthrough equals salsa frame's picture", async ({ page }) => {
  desktop = await rdpDesktopFor(env('SALSA_E2E_STATE'), ['--codec', 'progressive']);
  const v = desktop.vnc;
  await openDesktop(page, desktop.target);
  await egressShown(page, 'passthrough');
  // The shadow server repaints the still screen 32 times a second: the page's composite and salsa
  // frame's picture are of the same frames.
  await expect
    .poll(
      async () => {
        const mine = await desktopSnapshot(page);
        const theirs = (await devStats(page))['video']?.['frame']?.['picture']?.['sha256'];
        return mine !== null && mine.rgbSha256 === theirs;
      },
      { timeout: 10_000, intervals: [200, 300, 500] },
    )
    .toBe(true);
  await psnrAtLeast(page, v, PROGRESSIVE_DB);
  const stats = await desktopStats(page);
  expect(Object.keys(stats.passthrough?.codecs ?? {})).toEqual(['progressive']);
});

test('the compositor equals salsa frame frame by frame on the fixtures', async ({ page }) => {
  const dir = mkdtempSync(path.join(os.tmpdir(), 'salsa-swpd-'));
  try {
    const removeTarget = await replayPage(page);
    try {
      for (const name of ['compositor.sgfx', 'windows-clearcodec.sgfx', 'shadow-progressive.sgfx']) {
        const out = path.join(dir, `${name}.swpd`);
        const report = gfxReplay(path.join(fixtures, name), '--frames', '--swp', out);
        expect(report.ended).toBe('end');
        expect(report.frames?.length ?? 0).toBeGreaterThan(0);
        const swpd = readFileSync(out).toString('base64');
        const result = await hookOf(page).replayDisplay(swpd);
        expect(result.error, name).toBeNull();
        expect(result.shas, name).toEqual(report.frames!.map((f) => f.sha256));
      }
    } finally {
      removeTarget();
    }
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('a passthrough primary that resumes without its picture continues over V', async ({ page }) => {
  desktop = await rdpDesktopFor(env('SALSA_E2E_STATE'));
  const v = desktop.vnc;
  await openDesktop(page, desktop.target);
  await egressShown(page, 'passthrough');
  // A fresh resume: no display_seq, so the display stream can't continue.
  await hookOf(page).dropConnection(true);
  await expect(page.getByTestId('app-session-status')).toHaveText('Open', { timeout: 10_000 });
  await egressShown(page, 'v', 10_000);
  await expect
    .poll(async () => (await desktopStats(page)).video?.keyframes ?? 0, { timeout: 10_000 })
    .toBeGreaterThanOrEqual(1);
  await expect(desktopElement(page).getByTestId('desktop-canvas')).toBeVisible();
  await expect(desktopElement(page).getByTestId('desktop-gl')).toBeHidden();
  await clickXterm(page);
  await typeKeys(page, 'echo resumed-over-v > resumed.txt');
  await page.keyboard.press('Enter');
  await fileHolds(v, 'resumed.txt', 'resumed-over-v');
});

test('a viewer who joins a passthrough session gets V while the primary keeps passthrough', async ({ page, browser }) => {
  desktop = await rdpDesktopFor(env('SALSA_E2E_STATE'));
  const v = desktop.vnc;
  await openDesktop(page, desktop.target);
  await egressShown(page, 'passthrough');
  const link = await copiedJoinLink(page);
  const context = await browser.newContext({ ignoreHTTPSErrors: true });
  const viewer = await context.newPage();
  try {
    await viewer.goto(link);
    await expect(viewer.getByTestId('app-session-status')).toHaveText('Open');
    expect((await hookOf(viewer).state())?.role).toBe('viewer');
    await egressShown(viewer, 'v', 5000);
    await egressShown(page, 'passthrough');
    const before = (await desktopStats(page)).passthrough?.frames ?? 0;
    // The screen changes: the primary's frames go on over passthrough.
    x11(v, 'xdotool', ['mousemove', '200', '100']);
    x11(v, 'xdotool', ['type', '--delay', '50', 'still-passthrough']);
    await expect
      .poll(async () => (await desktopStats(page)).passthrough?.frames ?? 0, { timeout: 5000 })
      .toBeGreaterThan(before);
    expect((await desktopStats(page)).egress).toBe('passthrough');
  } finally {
    await context.close();
  }
});

test('a lean session runs passthrough alone, refuses a join and ends when its primary closes it', async ({ page, browser }) => {
  const url = env('SALSA_LEAN_URL');
  desktop = await rdpDesktopFor(env('SALSA_E2E_LEAN_STATE'), [], { lean: true });
  await openDesktop(page, desktop.target, undefined, '', url);
  await egressShown(page, 'passthrough');
  const id = await sessionId(page);
  expect(id).toMatch(/^s-/);
  const processes = sessionProcesses(id);
  expect(processes.filter((l) => / adapter /.test(l)), processes.join('\n')).toHaveLength(1);
  expect(processes.filter((l) => / (frame|encode) /.test(l)), processes.join('\n')).toHaveLength(0);
  // A join is refused.
  const link = await copiedJoinLink(page);
  const context = await browser.newContext({ ignoreHTTPSErrors: true });
  try {
    const joiner = await context.newPage();
    await joiner.goto(link);
    await expect(joiner.getByTestId('app-session-status')).toHaveText('Failed');
    await expect(joiner.getByTestId('app-session-error')).toHaveAttribute('data-code', 'lean_session');
    expect((await hookOf(joiner).state())?.error).toBe('lean_session');
  } finally {
    await context.close();
  }
  // Its primary's Close ends it at once (a dropped connection lingers for a resume): its
  // adapter goes within 5 s.
  await closeSession(page);
  await expect.poll(() => sessionProcesses(id).length, { timeout: 5000 }).toBe(0);
});

test('classes are per target: a full target beside a lean one runs its display processes', async ({ page }) => {
  // The lean server's targets are full unless their class says lean.
  const url = env('SALSA_LEAN_URL');
  desktop = await rdpDesktopFor(env('SALSA_E2E_LEAN_STATE'));
  await openDesktop(page, desktop.target, undefined, '', url);
  await egressShown(page, 'passthrough');
  const id = await sessionId(page);
  await expect
    .poll(() => sessionProcesses(id).filter((l) => / (frame|encode) /.test(l)).length, { timeout: 5000 })
    .toBe(2);
  expect((await devStats(page, url))['video']['class']).toBe('full');
});

// The 2D compositor (compositor2d.ts), which draws passthrough where the browser renders WebGL in
// software: the same pictures, byte for byte, as the WebGL2 compositor's above.

test('an rdp desktop over passthrough with the 2D compositor is the X screen exactly, and its canvas shows every present', async ({ page }) => {
  desktop = await rdpDesktopFor(env('SALSA_E2E_STATE'));
  const v = desktop.vnc;
  await composeWith(page, '2d');
  const shows = () =>
    expect.poll(() => canvasShowsPicture(page, 'desktop-gl'), { timeout: 10_000, intervals: [200, 300, 500] }).toBe(true);
  await openDesktop(page, desktop.target);
  await egressShown(page, 'passthrough');
  const stats = await desktopStats(page);
  expect(stats.passthrough?.renderer).toMatch(/^2D canvas \(WebGL: /);
  expect(stats.passthrough?.output).toEqual([1024, 768]);
  await expect(desktopElement(page).getByTestId('desktop-gl')).toBeVisible();
  await expect(desktopElement(page).getByTestId('desktop-canvas')).toBeHidden();
  await pixelsEqualXwd(page, v, 10_000);
  await shows();
  // Later frames change a part of the picture: only that part is put on the canvas, and the
  // canvas is the X screen still.
  const before = (await desktopStats(page)).passthrough?.frames ?? 0;
  await clickXterm(page);
  await typeKeys(page, 'echo typed-over-the-2d-compositor > pt2d.txt');
  await page.keyboard.press('Enter');
  await fileHolds(v, 'pt2d.txt', 'typed-over-the-2d-compositor', 3000);
  await expect.poll(async () => (await desktopStats(page)).passthrough?.frames ?? 0).toBeGreaterThan(before);
  await pixelsEqualXwd(page, v, 10_000);
  await shows();
  expect((await desktopStats(page)).passthrough?.codecs['planar']).toBeGreaterThan(0);
  // A second session in the same page, from home after Close.
  await closeSession(page);
  await reopen(page, desktop.target);
  await egressShown(page, 'passthrough');
  expect((await desktopStats(page)).passthrough?.renderer).toMatch(/^2D canvas \(WebGL: /);
  await pixelsEqualXwd(page, v, 10_000);
  await shows();
});

test("Progressive over passthrough with the 2D compositor equals salsa frame's picture", async ({ page }) => {
  desktop = await rdpDesktopFor(env('SALSA_E2E_STATE'), ['--codec', 'progressive']);
  const v = desktop.vnc;
  await composeWith(page, '2d');
  await openDesktop(page, desktop.target);
  await egressShown(page, 'passthrough');
  await expect
    .poll(
      async () => {
        const mine = await desktopSnapshot(page);
        const theirs = (await devStats(page))['video']?.['frame']?.['picture']?.['sha256'];
        return mine !== null && mine.rgbSha256 === theirs;
      },
      { timeout: 10_000, intervals: [200, 300, 500] },
    )
    .toBe(true);
  await psnrAtLeast(page, v, PROGRESSIVE_DB);
  const stats = await desktopStats(page);
  expect(stats.passthrough?.renderer).toMatch(/^2D canvas \(WebGL: /);
  expect(Object.keys(stats.passthrough?.codecs ?? {})).toEqual(['progressive']);
});

test('the 2D compositor equals salsa frame frame by frame on the fixtures', async ({ page }) => {
  const dir = mkdtempSync(path.join(os.tmpdir(), 'salsa-swpd-'));
  try {
    await composeWith(page, '2d');
    const removeTarget = await replayPage(page);
    try {
      for (const name of ['compositor.sgfx', 'windows-clearcodec.sgfx', 'shadow-progressive.sgfx']) {
        const out = path.join(dir, `${name}.swpd`);
        const report = gfxReplay(path.join(fixtures, name), '--frames', '--swp', out);
        expect(report.ended).toBe('end');
        expect(report.frames?.length ?? 0).toBeGreaterThan(0);
        const swpd = readFileSync(out).toString('base64');
        const result = await hookOf(page).replayDisplay(swpd);
        expect(result.error, name).toBeNull();
        expect(result.shas, name).toEqual(report.frames!.map((f) => f.sha256));
      }
    } finally {
      removeTarget();
    }
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('a page left to choose composes with 2D where its WebGL is software, and with WebGL2 anywhere else', async ({ page }) => {
  desktop = await rdpDesktopFor(env('SALSA_E2E_STATE'));
  const v = desktop.vnc;
  // What the browser's WebGL is: the WebGL2 compositor's renderer, asked for by name.
  await composeWith(page, 'gl');
  await openDesktop(page, desktop.target);
  await egressShown(page, 'passthrough');
  const webgl = (await desktopStats(page)).passthrough?.renderer ?? '';
  expect(webgl).not.toBe('');
  expect(webgl).not.toMatch(/^2D canvas/);
  const software = /swiftshader|llvmpipe|softpipe|lavapipe|swrast|basic render|software/i.test(webgl);
  await closeSession(page);
  // Left to itself, on a new document.
  await composeWith(page, 'auto');
  await openDesktop(page, desktop.target);
  await egressShown(page, 'passthrough');
  const chosen = (await desktopStats(page)).passthrough?.renderer;
  expect(chosen).toBe(software ? `2D canvas (WebGL: ${webgl})` : webgl);
  await pixelsEqualXwd(page, v, 10_000);
});
