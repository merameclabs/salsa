import { type ChildProcess, spawn, spawnSync } from 'node:child_process';
import { existsSync, readFileSync, writeFileSync } from 'node:fs';

import { type Page, expect, test } from '@playwright/test';

import { appUrl, timedDesktopOpen } from './app-helpers.ts';
import { closeSession, desktopQuery, desktopStats, keyLatencies } from './desktop-app-helpers.ts';
import {
  type Desktop,
  TICKS_PER_SECOND,
  browserProcesses,
  cpuTicks,
  env,
  rdpDesktopFor,
  renderers,
  summary,
  x11,
  xEnv,
} from './desktop-helpers.ts';

// Passthrough's performance in Chromium (`measure pt`). Both tests open their
// target with `?egress=passthrough`, whatever the page's default.
// - Test 7: on a 1024 × 768 Planar testenv, 10 opens timed from the click to the first present,
//   then 60 keys into the xterm, each from its keydown to the first present after it.
// - Test 8: on a 1920 × 1080 Progressive testenv, the office load for 30 s (typing at 6
//   characters a second, 10 wheel notches up and down every 5 s): the browser's renderer
//   processes' CPU (the display worker and the pool run in them) as a percentage of one core,
//   SwiftShader's GPU process's beside it, the frames' times, presents a second, and the pool.
// With SALSA_PT_PERF_OUT set, each merges its keys into the JSON object in that file
// (checks/33-gfx-passthrough-wasm-codecs-and/pt-perf.sh); without it, each runs a short version (2 opens and 5 keys; 3 s of load) and
// checks that it ran.

const out = process.env['SALSA_PT_PERF_OUT'];
const OPENS = out ? 10 : 2;
const KEYS = out ? 60 : 5;
const LOAD_MS = out ? 30_000 : 3000;

test.use({ viewport: { width: 2100, height: 1400 } });

let desktop: Desktop | undefined;
let children: ChildProcess[] = [];

test.afterEach(async () => {
  for (const c of children) c.kill('SIGTERM');
  children = [];
  await desktop?.done();
  desktop = undefined;
});

/** Merges `keys` into the JSON object in $SALSA_PT_PERF_OUT. */
function report(keys: Record<string, unknown>): void {
  if (!out) return;
  const before = existsSync(out) ? (JSON.parse(readFileSync(out, 'utf8') || '{}') as Record<string, unknown>) : {};
  writeFileSync(out, `${JSON.stringify({ ...before, ...keys })}\n`);
}

/** The browser's renderer processes, and its GPU's. */
async function measured(page: Page): Promise<{ renderers: number[]; gpu: number[] }> {
  return { renderers: await renderers(page), gpu: await browserProcesses(page, 'GPU') };
}

test('passthrough first frame and key-to-present @pt-perf', async ({ page }) => {
  test.setTimeout(300_000);
  desktop = await rdpDesktopFor(env('SALSA_E2E_STATE'));
  await page.goto(appUrl(desktopQuery('passthrough')));
  const firstFrames: number[] = [];
  for (let i = 0; i < OPENS; i++) {
    firstFrames.push(await timedDesktopOpen(page, desktop.target));
    expect((await desktopStats(page)).egress).toBe('passthrough');
    if (i < OPENS - 1) await closeSession(page);
  }
  // The Planar target sends a frame only when the screen changed: the first present after a key
  // is its echo.
  const keys = await keyLatencies(page, KEYS);
  await closeSession(page);
  const result = { first_frame_ms: summary(firstFrames), key_to_present_ms: summary(keys) };
  expect(result.first_frame_ms.n).toBe(OPENS);
  expect(result.key_to_present_ms.n).toBe(KEYS);
  report(result);
});

test('passthrough client cost on a 1080p Progressive office stream @pt-perf', async ({ page }) => {
  test.setTimeout(300_000);
  desktop = await rdpDesktopFor(env('SALSA_E2E_STATE'), ['--size', '1920x1080', '--codec', 'progressive']);
  const v = desktop.vnc;
  await page.goto(appUrl(desktopQuery('passthrough')));
  await timedDesktopOpen(page, desktop.target);
  expect((await desktopStats(page)).egress).toBe('passthrough');
  expect((await desktopStats(page)).surface).toEqual([1920, 1080]);
  // The office load: a second xterm under the pointer, its scrollback filled.
  const xterm = spawn('xterm', ['-geometry', '200x45+0+0', '-fa', 'monospace', '-fs', '11', '-e', 'bash', '--noprofile', '--norc'], {
    env: xEnv(v.display),
    stdio: 'ignore',
  });
  children.push(xterm);
  const mapped = spawnSync('timeout', ['10', 'xdotool', 'search', '--sync', '--pid', String(xterm.pid)], { env: xEnv(v.display) });
  expect(mapped.status, "the office xterm didn't map").toBe(0);
  x11(v, 'xdotool', ['mousemove', '960', '500']);
  x11(v, 'xdotool', ['type', '--delay', '20', 'seq 1 3000']);
  x11(v, 'xdotool', ['key', 'Return']);
  x11(v, 'xdotool', ['type', '--delay', '20', 'cat > /dev/null']);
  x11(v, 'xdotool', ['key', 'Return']);
  await expect.poll(async () => (await desktopStats(page)).passthrough?.frames ?? 0, { timeout: 20_000 }).toBeGreaterThan(30);

  const { renderers, gpu } = await measured(page);
  expect(renderers.length).toBeGreaterThan(0);
  const framesBefore = (await desktopStats(page)).passthrough?.frames ?? 0;
  const [r0, g0, t0] = [cpuTicks(renderers), cpuTicks(gpu), performance.now()];
  // Typing at 6 characters a second, Enter every 60; every 5 s, 10 notches up and 10 down.
  const line = 'Salsa passes this desktop through to the browser, which deco';
  const typist = spawn('xdotool', ['type', '--delay', '166', `${line}\n`.repeat(Math.ceil(LOAD_MS / 10_000))], {
    env: xEnv(v.display),
    stdio: 'ignore',
  });
  children.push(typist);
  const end = t0 + LOAD_MS;
  await page.waitForTimeout(Math.min(2000, LOAD_MS / 2));
  while (performance.now() < end) {
    x11(v, 'xdotool', ['click', '--repeat', '10', '--delay', '30', '4']);
    x11(v, 'xdotool', ['click', '--repeat', '10', '--delay', '30', '5']);
    await page.waitForTimeout(Math.max(0, Math.min(4400, end - performance.now())));
  }
  const [r1, g1, t1] = [cpuTicks(renderers), cpuTicks(gpu), performance.now()];
  typist.kill('SIGTERM');
  const stats = (await desktopStats(page)).passthrough;
  expect(stats).not.toBeNull();
  const seconds = (t1 - t0) / 1000;
  const pct = (dt: number) => Math.round(((dt / TICKS_PER_SECOND / seconds) * 100) * 10) / 10;
  const result = {
    client_cpu_pct: pct(r1 - r0),
    gpu_cpu_pct: pct(g1 - g0),
    frame_ms: stats!.frame_ms,
    fps: Math.round(((stats!.frames - framesBefore) / seconds) * 10) / 10,
    pool: stats!.pool,
    renderer: stats!.renderer,
  };
  expect(result.frame_ms.n).toBeGreaterThan(0);
  expect(result.fps).toBeGreaterThan(0);
  expect(result.pool).toBeGreaterThanOrEqual(1);
  await closeSession(page);
  report(result);
});
