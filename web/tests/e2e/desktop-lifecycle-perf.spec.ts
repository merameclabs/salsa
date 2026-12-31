import { type ChildProcess, spawn, spawnSync } from 'node:child_process';
import { writeFileSync } from 'node:fs';

import { type Page, expect, test } from '@playwright/test';

import { appUrl, timedDesktopOpen, withHook } from './app-helpers.ts';
import { closeSession, desktopQuery, desktopStats, presents, setVisibility } from './desktop-app-helpers.ts';
import { type Desktop, TICKS_PER_SECOND, type Vnc, cpuTicks, env, rdpDesktopFor, renderers, x11, xEnv } from './desktop-helpers.ts';

// The page's cost while hidden and away (`measure pt_lifecycle`): test 9, on
// a `full` server and a 1920 × 1080 Progressive testenv under the office load (typing at 6
// characters a second, 10 wheel notches up and down every 5 s), opened with `?egress=passthrough`.
// Three windows (visible; hidden; away, after a 1 s grace), each the renderer processes' CPU as a
// percentage of one core; the presents over the hidden window; and the time from visible to the
// first present over 5 away-and-back cycles of 2 s. With SALSA_LIFECYCLE_PERF_OUT set it writes its
// JSON there (checks/34-gfx-acks-resume-and-the/lifecycle-perf.sh) with 10 s windows; without it, a short version (2 s windows,
// 2 cycles) checks that it runs.

const out = process.env['SALSA_LIFECYCLE_PERF_OUT'];
const WINDOW_MS = out ? 10_000 : 2000;
const CYCLES = out ? 5 : 2;
const CYCLE_MS = 2000;

test.use({ viewport: { width: 2100, height: 1400 } });

let desktop: Desktop | undefined;
let children: ChildProcess[] = [];

test.afterEach(async () => {
  for (const c of children) c.kill('SIGTERM');
  children = [];
  await desktop?.done();
  desktop = undefined;
});

/** `ms` of the office load's wheel (10 notches up and 10 down every 5 s); the typist runs apart. */
async function wheelFor(page: Page, v: Vnc, ms: number): Promise<void> {
  const end = performance.now() + ms;
  let next = performance.now();
  while (performance.now() < end) {
    if (performance.now() >= next) {
      x11(v, 'xdotool', ['click', '--repeat', '10', '--delay', '30', '4']);
      x11(v, 'xdotool', ['click', '--repeat', '10', '--delay', '30', '5']);
      next += 5000;
    }
    await page.waitForTimeout(Math.max(0, Math.min(next, end) - performance.now()));
  }
}

/** The renderers' CPU over `ms` of load, as a percentage of one core. */
async function cpuOver(page: Page, v: Vnc, pids: number[], ms: number): Promise<number> {
  const [c0, t0] = [cpuTicks(pids), performance.now()];
  await wheelFor(page, v, ms);
  const [c1, t1] = [cpuTicks(pids), performance.now()];
  return Math.round(((c1 - c0) / TICKS_PER_SECOND / ((t1 - t0) / 1000)) * 1000) / 10;
}

/** Shows the page, and times it to the first present after it. */
async function timedReturn(page: Page): Promise<number> {
  await withHook(page);
  const shown = await page.evaluate(() => {
    const t = performance.timeOrigin + performance.now();
    window.__salsaAppTest.of().setVisibility(null);
    return t;
  });
  await expect
    .poll(async () => (await presents(page)).some((p) => p.at >= shown), { timeout: 10_000, intervals: [20, 50, 100] })
    .toBe(true);
  return (await presents(page)).find((p) => p.at >= shown)!.at - shown;
}

function percentiles(samples: number[]): { n: number; p50: number | null; p95: number | null } {
  const sorted = [...samples].sort((a, b) => a - b);
  const at = (p: number) => (sorted.length === 0 ? null : Math.round(sorted[Math.floor((sorted.length - 1) * p)]! * 10) / 10);
  return { n: sorted.length, p50: at(0.5), p95: at(0.95) };
}

test('client cost while hidden and away on a 1080p Progressive office stream @lifecycle-perf', async ({ page }) => {
  test.setTimeout(300_000);
  desktop = await rdpDesktopFor(env('SALSA_E2E_STATE'), ['--size', '1920x1080', '--codec', 'progressive']);
  const v = desktop.vnc;
  await page.goto(appUrl(desktopQuery('passthrough')));
  await timedDesktopOpen(page, desktop.target);
  expect((await desktopStats(page)).egress).toBe('passthrough');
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
  const pids = await renderers(page);
  expect(pids.length).toBeGreaterThan(0);
  // Typing at 6 characters a second, Enter every 60, for the whole test.
  const line = 'Salsa passes this desktop through to the browser, which deco';
  const total = 3 * WINDOW_MS + CYCLES * (CYCLE_MS + 2000) + 30_000;
  const typist = spawn('xdotool', ['type', '--delay', '166', `${line}\n`.repeat(Math.ceil(total / 10_000))], {
    env: xEnv(v.display),
    stdio: 'ignore',
  });
  children.push(typist);

  const visible = await cpuOver(page, v, pids, WINDOW_MS);
  // Hidden: applying and decoding, drawing nothing. The window's presents count from the display
  // worker's taking the hide: a present it decided before that may reach the page a moment after
  // setVisibility returns, and is the visible page's.
  await setVisibility(page, 'hidden');
  await expect.poll(async () => (await desktopStats(page)).presentingTaken?.on).toBe(false);
  const before = await desktopStats(page);
  const hidden = await cpuOver(page, v, pids, WINDOW_MS);
  const after = await desktopStats(page);
  expect(after.visibility).toBe('hidden');
  expect(after.passthrough?.frames ?? 0, 'the hidden page applied no frame').toBeGreaterThan(before.passthrough?.frames ?? 0);
  // Away, after a 1 s grace: the slot lapses and its stream stops.
  await setVisibility(page, 'hidden', 1000);
  await page.waitForTimeout(1000);
  await expect.poll(async () => (await desktopStats(page)).visibility).toBe('away');
  const away = await cpuOver(page, v, pids, WINDOW_MS);

  const returns: number[] = [];
  for (let k = 0; k < CYCLES; k++) {
    if (k > 0) {
      await setVisibility(page, 'hidden', 200);
      await page.waitForTimeout(CYCLE_MS);
      expect((await desktopStats(page)).visibility).toBe('away');
    }
    returns.push(await timedReturn(page));
    // Back over V, and shown for a while before the next cycle.
    expect((await desktopStats(page)).egress).toBe('v');
    await page.waitForTimeout(CYCLE_MS);
  }
  typist.kill('SIGTERM');
  const result = {
    visible_cpu_pct: visible,
    hidden_cpu_pct: hidden,
    away_cpu_pct: away,
    presents_while_hidden: after.frames - before.presentingTaken!.frames,
    return_ms: percentiles(returns),
  };
  expect(result.return_ms.n).toBe(CYCLES);
  expect(result.visible_cpu_pct).toBeGreaterThan(0);
  await closeSession(page);
  if (out) writeFileSync(out, `${JSON.stringify(result)}\n`);
});
