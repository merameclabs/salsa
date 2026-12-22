import { type ChildProcess, spawn } from 'node:child_process';

import { type Page, expect, test } from '@playwright/test';

import { hookOf } from './app-helpers.ts';
import {
  clickXterm,
  closeSession,
  desktopSnapshot,
  desktopStats,
  devStats,
  egressShown,
  openDesktop,
  pixelsEqualXwd,
  psnrAtLeast,
  reopen,
  sessionId,
  setVisibility,
} from './desktop-app-helpers.ts';
import { type Desktop, type Vnc, env, fileHolds, rdpDesktopFor, sessionProcesses, typeKeys, x11, xEnv } from './desktop-helpers.ts';

// The hidden-tab lifecycle, resume within the replay bound, and lost pictures. Headless
// Chrome never hides a page, so the tests drive the page's lifecycle through the test hook's
// `setVisibility`, which feeds the same lifecycle as a `visibilitychange`, with a short grace in
// place of the page's 60 s. Each test has a testenv of its own: `rdpDesktopFor` (Planar), on the
// shared `--dev` server, or the lean one. In the app: a session opened again
// after Close is a new element, with a display worker and a WebGL context of its own (the old
// page's one desktop kept its worker from session to session).

test.use({ viewport: { width: 1400, height: 1300 } });

/** V's luma PSNR against xwd, as the V tests ask it. */
const PSNR_DB = 40;

let desktop: Desktop | undefined;
let players: ChildProcess[] = [];

test.afterEach(async () => {
  for (const p of players) p.kill('SIGTERM');
  players = [];
  await desktop?.done();
  desktop = undefined;
});

/** A program on the testenv's display, in the background, until the test ends or `stop`. */
function onDisplay(v: Vnc, program: string, args: string[]): ChildProcess {
  const child = spawn(program, args, { env: { ...xEnv(v.display), SDL_VIDEODRIVER: 'x11' }, stdio: 'ignore' });
  players.push(child);
  return child;
}

/** ffplay's testsrc2 (640 × 360, 30 fps) playing on the testenv's display. */
async function playVideo(v: Vnc): Promise<ChildProcess> {
  const child = onDisplay(v, 'ffplay', [
    '-loglevel', 'quiet', '-f', 'lavfi', '-i', 'testsrc2=size=640x360:rate=30', '-left', '200', '-top', '150',
  ]);
  await new Promise((resolve) => setTimeout(resolve, 1000));
  expect(child.exitCode, 'ffplay stopped').toBeNull();
  return child;
}

/** Stops a program started with `onDisplay`, and gives the xterm the X focus back: with no window
 * manager, X drops the input focus with the window. */
async function stop(v: Vnc, child: ChildProcess): Promise<void> {
  if (child.exitCode === null) {
    const gone = new Promise((resolve) => child.once('exit', resolve));
    child.kill('SIGTERM');
    await gone;
  }
  x11(v, 'xdotool', ['search', '--class', 'XTerm', 'windowfocus', '--sync']);
}

/** Drops the connection, and waits for the resume: open again, and continued (`resumes` 1). */
async function dropAndContinue(page: Page): Promise<void> {
  await hookOf(page).dropConnection();
  await expect
    .poll(async () => (await desktopStats(page)).passthrough?.resumes ?? 0, { timeout: 10_000 })
    .toBe(1);
  await expect(page.getByTestId('app-session-status')).toHaveText('Open', { timeout: 10_000 });
  await egressShown(page, 'passthrough');
  expect((await desktopStats(page)).video).toBeNull();
}

test('a passthrough primary that resumes within the replay bound continues over passthrough', async ({ page }) => {
  desktop = await rdpDesktopFor(env('SALSA_E2E_STATE'));
  const v = desktop.vnc;
  await openDesktop(page, desktop.target);
  await egressShown(page, 'passthrough');
  await pixelsEqualXwd(page, v);
  await dropAndContinue(page);
  await clickXterm(page);
  await typeKeys(page, 'echo resumed-over-passthrough > rp.txt');
  await page.keyboard.press('Enter');
  await fileHolds(v, 'rp.txt', 'resumed-over-passthrough', 3000);
  await pixelsEqualXwd(page, v);
  expect((await desktopStats(page)).egress).toBe('passthrough');
});

test('a lean session resumes over passthrough after a drop', async ({ page }) => {
  const url = env('SALSA_LEAN_URL');
  desktop = await rdpDesktopFor(env('SALSA_E2E_LEAN_STATE'), [], { lean: true });
  const v = desktop.vnc;
  await openDesktop(page, desktop.target, undefined, '', url);
  await egressShown(page, 'passthrough');
  const id = await sessionId(page);
  const adapters = () => sessionProcesses(id).filter((l) => / adapter /.test(l));
  const before = adapters();
  expect(before, sessionProcesses(id).join('\n')).toHaveLength(1);
  await dropAndContinue(page);
  expect(adapters()).toEqual(before);
  expect(sessionProcesses(id).filter((l) => / (frame|encode) /.test(l))).toHaveLength(0);
  await clickXterm(page);
  await typeKeys(page, 'echo resumed-over-passthrough > rp.txt');
  await page.keyboard.press('Enter');
  await fileHolds(v, 'rp.txt', 'resumed-over-passthrough', 3000);
  await pixelsEqualXwd(page, v);
  expect(adapters()).toEqual(before);
});

test('a hidden page keeps its picture current and presents it at once when shown', async ({ page }) => {
  desktop = await rdpDesktopFor(env('SALSA_E2E_STATE'));
  const v = desktop.vnc;
  await openDesktop(page, desktop.target);
  await egressShown(page, 'passthrough');
  await pixelsEqualXwd(page, v);
  await setVisibility(page, 'hidden');
  await expect.poll(async () => (await desktopStats(page)).visibility).toBe('hidden');
  // Presents count from the display worker's taking the hide: one it decided before that may
  // reach the page a moment later, and is the visible page's.
  await expect.poll(async () => (await desktopStats(page)).presentingTaken?.on).toBe(false);
  const before = await desktopStats(page);
  const hiddenFrom = before.presentingTaken!.frames;
  onDisplay(v, 'xmessage', ['-geometry', '+300+300', 'drawn while the page is hidden']);
  // The page applies the frames and presents none of them.
  await expect
    .poll(async () => (await desktopStats(page)).passthrough?.frames ?? 0, { timeout: 5000 })
    .toBeGreaterThan(before.passthrough?.frames ?? 0);
  await page.waitForTimeout(1000);
  expect((await desktopStats(page)).frames).toBe(hiddenFrom);
  const stats = await devStats(page);
  expect(stats['video']['primary']['visibility']).toBe('hidden');
  expect(stats['video']['pacing']).toBe('frame');
  // Shown again: its current picture at once.
  await setVisibility(page, null);
  await pixelsEqualXwd(page, v, 1000);
  expect((await desktopStats(page)).frames).toBeGreaterThan(hiddenFrom);
  await egressShown(page, 'passthrough');
});

test('a passthrough primary away past its grace comes back over V in full', async ({ page }) => {
  desktop = await rdpDesktopFor(env('SALSA_E2E_STATE'));
  const v = desktop.vnc;
  await openDesktop(page, desktop.target);
  await egressShown(page, 'passthrough');
  await setVisibility(page, 'hidden', 500);
  await page.waitForTimeout(1500);
  expect((await desktopStats(page)).visibility).toBe('away');
  await expect
    .poll(async () => (await devStats(page))['video']['primary']['lapsed'], { timeout: 5000 })
    .toBe(true);
  await setVisibility(page, null);
  await egressShown(page, 'v', 5000);
  await expect
    .poll(async () => (await desktopStats(page)).video?.keyframes ?? 0, { timeout: 5000 })
    .toBeGreaterThanOrEqual(1);
  await clickXterm(page);
  await typeKeys(page, 'echo back-over-v > away.txt');
  await page.keyboard.press('Enter');
  await fileHolds(v, 'away.txt', 'back-over-v', 3000);
});

test("a lean session away past its grace suppresses the target's output and comes back over passthrough", async ({ page }) => {
  const url = env('SALSA_LEAN_URL');
  desktop = await rdpDesktopFor(env('SALSA_E2E_LEAN_STATE'), [], { lean: true });
  const v = desktop.vnc;
  await openDesktop(page, desktop.target, undefined, '', url);
  await egressShown(page, 'passthrough');
  const video = await playVideo(v);
  try {
    await setVisibility(page, 'hidden', 500);
    await expect
      .poll(async () => (await devStats(page, url))['gfx']['suppressed'], { timeout: 5000 })
      .toBe(true);
    // The target draws nothing while the page is away, though the video plays.
    const held = (await devStats(page, url))['gfx']['frames'] as number;
    await page.waitForTimeout(1500);
    expect((await devStats(page, url))['gfx']['frames']).toBe(held);
    await setVisibility(page, null);
    await expect
      .poll(async () => (await devStats(page, url))['gfx']['suppressed'], { timeout: 5000 })
      .toBe(false);
    await expect
      .poll(async () => (await devStats(page, url))['gfx']['frames'] as number, { timeout: 5000 })
      .toBeGreaterThan(held);
    expect((await desktopStats(page)).egress).toBe('passthrough');
  } finally {
    await stop(v, video);
  }
  await pixelsEqualXwd(page, v);
  await egressShown(page, 'passthrough');
});

test('a V viewer away past its grace gets a key frame when shown', async ({ page }) => {
  desktop = await rdpDesktopFor(env('SALSA_E2E_STATE'));
  const v = desktop.vnc;
  await openDesktop(page, desktop.target, 'v');
  await egressShown(page, 'v');
  await expect.poll(async () => (await desktopStats(page)).video?.keyframes ?? 0).toBeGreaterThanOrEqual(1);
  await setVisibility(page, 'hidden', 500);
  await expect.poll(async () => (await desktopStats(page)).visibility, { timeout: 5000 }).toBe('away');
  const before = (await desktopStats(page)).video?.keyframes ?? 0;
  await setVisibility(page, null);
  await expect
    .poll(async () => (await desktopStats(page)).video?.keyframes ?? 0, { timeout: 5000 })
    .toBeGreaterThan(before);
  await psnrAtLeast(page, v, PSNR_DB);
});

test('a reclaimed video decoder restarts from a key frame instead of failing the session', async ({ page }) => {
  desktop = await rdpDesktopFor(env('SALSA_E2E_STATE'));
  const v = desktop.vnc;
  await openDesktop(page, desktop.target, 'v');
  await egressShown(page, 'v');
  await expect.poll(async () => (await desktopStats(page)).video?.keyframes ?? 0).toBeGreaterThanOrEqual(1);
  const before = (await desktopStats(page)).video?.keyframes ?? 0;
  await hookOf(page).reclaimDecoder();
  await expect.poll(async () => (await desktopStats(page)).lost).toBe(1);
  await expect
    .poll(async () => (await desktopStats(page)).video?.keyframes ?? 0, { timeout: 5000 })
    .toBeGreaterThan(before);
  await expect(page.getByTestId('app-session-status')).toHaveText('Open');
  await expect(page.getByTestId('app-session-error')).toBeHidden();
  expect((await hookOf(page).state())?.error).toBeNull();
  await clickXterm(page);
  await typeKeys(page, 'echo reclaimed > reclaimed.txt');
  await page.keyboard.press('Enter');
  await fileHolds(v, 'reclaimed.txt', 'reclaimed', 3000);
  expect((await desktopStats(page)).lost).toBe(1);
});

test('a lean page whose host resets in-channel comes back over passthrough at an Epoch of its own', async ({ page }) => {
  // The patched shadow server, probed with --epoch (it resets as
  // Text), as a lean target. A lost WebGL context, then a resume without the page's picture, each
  // start the stream again at an Epoch the session asks for: no V, and no display process.
  const url = env('SALSA_LEAN_URL');
  desktop = await rdpDesktopFor(env('SALSA_E2E_LEAN_STATE'), ['--gfx-reset'], { lean: true, probe: [] });
  const v = desktop.vnc;
  await openDesktop(page, desktop.target, undefined, '', url);
  await egressShown(page, 'passthrough');
  const id = await sessionId(page);
  await hookOf(page).loseGl();
  await expect.poll(async () => (await desktopStats(page)).lost, { timeout: 5000 }).toBe(1);
  await expect.poll(async () => (await desktopStats(page)).epoch, { timeout: 5000 }).toBe(2);
  await egressShown(page, 'passthrough');
  await pixelsEqualXwd(page, v);
  await clickXterm(page);
  await typeKeys(page, 'echo lean-back > lean-back.txt');
  await page.keyboard.press('Enter');
  await fileHolds(v, 'lean-back.txt', 'lean-back', 3000);
  // A resume without its picture: the same.
  await hookOf(page).dropConnection(true);
  await expect(page.getByTestId('app-session-status')).toHaveText('Open', { timeout: 10_000 });
  await expect.poll(async () => (await desktopStats(page)).epoch, { timeout: 5000 }).toBe(3);
  await egressShown(page, 'passthrough');
  await pixelsEqualXwd(page, v);
  const stats = await devStats(page, url);
  expect(stats['video']['class']).toBe('lean');
  expect(stats['video']['epochs']['forced']).toBe(2);
  expect(stats['video']['frame']).toBeNull();
  expect(sessionProcesses(id).filter((l) => / (frame|encode) --session /.test(l))).toHaveLength(0);
});

test('a lost WebGL context continues over V in full and ends a lean session as display_lost', async ({ page }) => {
  desktop = await rdpDesktopFor(env('SALSA_E2E_STATE'));
  const v = desktop.vnc;
  await openDesktop(page, desktop.target);
  await egressShown(page, 'passthrough');
  await hookOf(page).loseGl();
  await egressShown(page, 'v', 5000);
  expect((await desktopStats(page)).lost).toBe(1);
  // The context was restored: a new session composes over passthrough again.
  await closeSession(page);
  await reopen(page, desktop.target);
  await egressShown(page, 'passthrough', 10_000);
  await pixelsEqualXwd(page, v);
  expect(await desktopSnapshot(page)).not.toBeNull();
  await closeSession(page);
  await desktop.done();

  // Lean: the session ends, as display_lost.
  const url = env('SALSA_LEAN_URL');
  desktop = await rdpDesktopFor(env('SALSA_E2E_LEAN_STATE'), [], { lean: true });
  await openDesktop(page, desktop.target, undefined, '', url);
  await egressShown(page, 'passthrough');
  const id = await sessionId(page);
  expect(sessionProcesses(id).filter((l) => / adapter /.test(l))).toHaveLength(1);
  await hookOf(page).loseGl();
  await expect(page.getByTestId('app-session-error')).toHaveAttribute('data-code', 'display_lost', { timeout: 5000 });
  expect((await hookOf(page).state())?.error).toBe('display_lost');
  await expect.poll(() => sessionProcesses(id).length, { timeout: 5000 }).toBe(0);
});
